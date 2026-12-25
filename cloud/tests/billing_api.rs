//! 会员/订单 HTTP 接口验收：鉴权、套餐列表、会员状态、下单幂等、订单轮询与取消、租户隔离。

mod common;

use common::*;

async fn body_json(res: Response<Body>) -> serde_json::Value {
    let text = body_text(res).await;
    serde_json::from_str(&text).unwrap_or_else(|_| panic!("不是合法 JSON: {text}"))
}
use serde_json::json;
use timerbox_cloud::membership::{self, Tier};
use timerbox_cloud::models::TenantId;
use timerbox_cloud::settings;

fn api(method: &str, uri: &str, token: &str, body: Option<serde_json::Value>) -> Request<Body> {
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
    assert_eq!(res.status(), StatusCode::OK);
    body_json(res).await["token"].as_str().unwrap().to_string()
}

async fn setup_tenant(t: &T, email: &str) -> (i64, String) {
    let id = auth::create_tenant(&t.pool, email, "password-123", false)
        .await
        .unwrap();
    let token = app_login(&t.app, email, "password-123").await;
    (id.0, token)
}

#[tokio::test]
async fn membership_endpoints_require_login_and_expose_plan_and_status() {
    let t = setup().await;
    // 未登录：401
    let res = send(&t.app, get_no_auth("/api/app/membership/plans")).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let (id, token) = setup_tenant(&t, "u@example.com").await;
    let res = send(
        &t.app,
        api("GET", "/api/app/membership/plans", &token, None),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_json(res).await;
    let plans = body["plans"].as_array().unwrap();
    assert_eq!(plans.len(), 5, "展示五档：Free/Starter/Plus/Pro/Max");
    let tiers: Vec<&str> = plans.iter().map(|p| p["tier"].as_str().unwrap()).collect();
    assert_eq!(tiers, ["free", "starter", "plus", "pro", "max"]);
    let plus = plans.iter().find(|p| p["tier"] == "plus").unwrap();
    assert_eq!(plus["name"], "Plus");
    assert_eq!(plus["subtitle"], "个人版");
    assert_eq!(plus["monthly_price_cents"], 690);
    // 四个周期价格，月付带首购价
    let periods = plus["periods"].as_array().unwrap();
    assert_eq!(periods.len(), 4);
    assert_eq!(periods[0]["months"], 1);
    assert_eq!(periods[0]["price_cents"], 690);
    assert_eq!(periods[0]["first_price_cents"], 190);
    assert_eq!(periods[3]["months"], 12);
    assert_eq!(periods[3]["price_cents"], 6624);

    // 会员状态：Free、开关关闭时沿用旧额度 10 任务
    let res = send(&t.app, api("GET", "/api/app/membership", &token, None)).await;
    assert_eq!(res.status(), StatusCode::OK);
    let s = body_json(res).await;
    assert_eq!(s["tier"], "free");
    assert_eq!(s["name"], "Free");
    assert_eq!(s["subtitle"], "免费版");
    assert_eq!(s["auto_renew"], false);
    assert_eq!(s["membership_enabled"], false);
    assert_eq!(s["entitlements"]["cloud_tasks"], 10);
    assert_eq!(s["entitlements"]["cloud_accounts"], 5);

    // 打开开关后 Free 变 1/3/30
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    let res = send(&t.app, api("GET", "/api/app/membership", &token, None)).await;
    let s = body_json(res).await;
    assert_eq!(s["entitlements"]["cloud_tasks"], 1);
    assert_eq!(s["entitlements"]["cloud_accounts"], 3);
    assert_eq!(s["usage"]["daily_cloud_runs"]["limit"], 30);
    let _ = id;
}

#[tokio::test]
async fn migrated_member_uses_real_subscription_until_expiry() {
    let t = setup().await;
    let (id, token) = setup_tenant(&t, "old@example.com").await;
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    sqlx::query("UPDATE tenants SET plan='legacy_invite' WHERE id=?")
        .bind(id)
        .execute(&t.pool)
        .await
        .unwrap();
    let now = chrono::Utc::now().timestamp();
    let end = now + 86400;
    sqlx::query("INSERT INTO subscriptions (tenant_id,tier,source,starts_at,ends_at) VALUES (?, 'plus','code',?,?)")
        .bind(id).bind(now - 600).bind(end).execute(&t.pool).await.unwrap();
    let status = || async {
        body_json(send(&t.app, api("GET", "/api/app/membership", &token, None)).await).await
    };
    let active = status().await;
    assert_eq!(active["tier"], "plus");
    assert_eq!(active["current_period_end"], end);
    assert_eq!(active["subscription_source"], "code");
    assert_eq!(active["entitlements"]["cloud_tasks"], 15);
    sqlx::query("UPDATE subscriptions SET ends_at=? WHERE tenant_id=?")
        .bind(now)
        .bind(id)
        .execute(&t.pool)
        .await
        .unwrap();
    let expired = status().await;
    assert_eq!(expired["tier"], "free");
    assert!(expired["current_period_end"].is_null());
    assert_eq!(expired["entitlements"]["cloud_tasks"], 1);
}

#[tokio::test]
async fn create_order_validates_input_prices_on_server_and_is_idempotent() {
    let t = setup().await;
    let (_id, token) = setup_tenant(&t, "u@example.com").await;

    // 不支持的套餐/周期
    for (tier, months) in [("free", 1), ("pro", 2), ("nope", 1), ("plus", 0)] {
        let res = send(
            &t.app,
            api(
                "POST",
                "/api/app/billing/orders",
                &token,
                Some(json!({"tier": tier, "months": months})),
            ),
        )
        .await;
        assert_eq!(
            res.status(),
            StatusCode::BAD_REQUEST,
            "{tier}/{months} 应被拒绝"
        );
    }

    // 正常下单：Plus 1 个月，首购 190 分 + 偏移（0..99）
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/billing/orders",
            &token,
            Some(json!({"tier": "plus", "months": 1, "idem_key": "click-1"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let order = body_json(res).await;
    assert_eq!(order["status"], "pending");
    assert_eq!(order["tier"], "plus");
    assert_eq!(order["tier_name"], "Plus");
    assert_eq!(order["price_kind"], "first");
    assert_eq!(order["list_price_cents"], 190);
    let pay = order["pay_cents"].as_i64().unwrap();
    assert!((190..290).contains(&pay), "应付 = 首购价 + 偏移");
    let no = order["order_no"].as_str().unwrap().to_string();

    // 同幂等键重复提交：返回同一订单，不产生第二单
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/billing/orders",
            &token,
            Some(json!({"tier": "plus", "months": 1, "idem_key": "click-1"})),
        ),
    )
    .await;
    assert_eq!(body_json(res).await["order_no"], no);

    // 第二单（不同 key）：常规价 690 附近，且应付金额不与未关闭订单撞车
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/billing/orders",
            &token,
            Some(json!({"tier": "plus", "months": 1, "idem_key": "click-2"})),
        ),
    )
    .await;
    let second = body_json(res).await;
    // 旧的首购单被取消后释放首购资格：新单仍按首购价计价，且应付金额不与旧单撞车
    assert_eq!(second["price_kind"], "first");
    assert_eq!(second["list_price_cents"], 190);
    assert_ne!(second["pay_cents"].as_i64().unwrap(), pay);
    let second_no = second["order_no"].as_str().unwrap().to_string();
    // P0-1：同租户创建新单时旧的待支付单自动取消
    let old = send(
        &t.app,
        api(
            "GET",
            &format!("/api/app/billing/orders/{no}"),
            &token,
            None,
        ),
    )
    .await;
    assert_eq!(old.status(), StatusCode::OK);
    assert_eq!(body_json(old).await["status"], "cancelled");

    // 轮询新订单
    let res = send(
        &t.app,
        api(
            "GET",
            &format!("/api/app/billing/orders/{second_no}"),
            &token,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["order_no"], second_no);

    // 订单列表
    let res = send(&t.app, api("GET", "/api/app/billing/orders", &token, None)).await;
    assert_eq!(body_json(res).await["orders"].as_array().unwrap().len(), 2);

    // 取消当前待支付订单：状态变 cancelled，再取消报错
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{second_no}/cancel"),
            &token,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{second_no}/cancel"),
            &token,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    // 关闭待支付的首购单不占用首购资格：再下月付单仍按首购价
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/billing/orders",
            &token,
            Some(json!({"tier": "starter", "months": 1, "idem_key": "after-cancel"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let again = body_json(res).await;
    assert_eq!(again["price_kind"], "first");
}

#[tokio::test]
async fn orders_and_payment_cannot_cross_tenants() {
    let t = setup().await;
    let (_id_a, token_a) = setup_tenant(&t, "pay-a@example.com").await;
    let (_id_b, token_b) = setup_tenant(&t, "pay-b@example.com").await;
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/billing/orders",
            &token_a,
            Some(json!({"tier": "starter", "months": 1, "idem_key": "k"})),
        ),
    )
    .await;
    let no = body_json(res).await["order_no"]
        .as_str()
        .unwrap()
        .to_string();
    // B 看不到、也取消不了 A 的订单
    let res = send(
        &t.app,
        api(
            "GET",
            &format!("/api/app/billing/orders/{no}"),
            &token_b,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{no}/cancel"),
            &token_b,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    // B 的列表为空
    let res = send(
        &t.app,
        api("GET", "/api/app/billing/orders", &token_b, None),
    )
    .await;
    assert_eq!(body_json(res).await["orders"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn expired_subscription_does_not_keep_paid_tier() {
    let t = setup().await;
    let id = TenantId(
        auth::create_tenant(&t.pool, "x@example.com", "password-123", false)
            .await
            .unwrap()
            .0,
    );
    let now = chrono::Utc::now().timestamp();
    sqlx::query(
        "INSERT INTO subscriptions (tenant_id,tier,status,source,source_ref,starts_at,ends_at,created_at) \
         VALUES (?,'plus','active','grant','g',?,?,?)",
    )
    .bind(id.0)
    .bind(now - 100)
    .bind(now + 100)
    .bind(now)
    .execute(&t.pool)
    .await
    .unwrap();
    assert_eq!(
        membership::effective_tier(&t.pool, id, now).await.unwrap(),
        Tier::Plus
    );
    assert_eq!(
        membership::effective_tier(&t.pool, id, now + 200)
            .await
            .unwrap(),
        Tier::Free
    );
}

fn get_no_auth(uri: &str) -> Request<Body> {
    Request::builder()
        .method("GET")
        .uri(uri)
        .body(Body::empty())
        .unwrap()
}
