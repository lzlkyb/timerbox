//! 用户申诉与退款申请 HTTP 验收：提交、资格、管理员处理（通过/驳回）、权限与租户隔离。

mod common;

use common::*;
use serde_json::json;
use timerbox_cloud::membership::{self, Tier};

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

async fn setup_tenant(t: &T, email: &str) -> (i64, String) {
    let id = auth::create_tenant(&t.pool, email, "password-123", false)
        .await
        .unwrap();
    let token = app_login(&t.app, email, "password-123").await;
    (id.0, token)
}

async fn setup_admin(t: &T, email: &str) -> String {
    let _ = auth::create_tenant(&t.pool, email, "password-123", true)
        .await
        .unwrap();
    app_login(&t.app, email, "password-123").await
}

/// 建一笔已支付订单（直接落库，避免依赖支付宝查账配置）。
async fn paid_order(
    t: &T,
    tenant_id: i64,
    order_no: &str,
    status: &str,
    paid_at: Option<i64>,
) -> i64 {
    let now = chrono::Utc::now().timestamp();
    sqlx::query(
        "INSERT INTO billing_orders (order_no, tenant_id, tier, months, channel, list_price_cents, pay_cents, price_kind, \
         status, pay_trade_no, created_at, expires_at, paid_at, idem_key) \
         VALUES (?, ?, 'plus', 1, 'alipay_bill', 1990, 1997, 'regular', ?, '', ?, ?, ?, ?)",
    )
    .bind(order_no)
    .bind(tenant_id)
    .bind(status)
    .bind(now - 600)
    .bind(now + 600)
    .bind(paid_at)
    .bind(format!("idem-{order_no}"))
    .execute(&t.pool)
    .await
    .unwrap();
    1997
}

#[tokio::test]
async fn user_submits_appeal_and_refund_request_with_ownership_checks() {
    let t = setup().await;
    let (a, token) = setup_tenant(&t, "aa@example.com").await;
    let (b, token_b) = setup_tenant(&t, "bb@example.com").await;
    let now = chrono::Utc::now().timestamp();
    let _ = paid_order(&t, a, "TBAAA0001", "paid", Some(now - 3600)).await;
    let _ = paid_order(&t, b, "TBBBB0001", "paid", Some(now - 3600)).await;

    // 退款资格：7 天内未使用
    let res = send(
        &t.app,
        api(
            "GET",
            "/api/app/billing/refund-eligibility?order_no=TBAAA0001",
            &token,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let v = body_json(res).await;
    assert_eq!(v["eligible"], true);

    // 不能对别人的订单申请退款
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/billing/appeals",
            &token,
            Some(json!({"kind": "refund_request", "order_no": "TBBBB0001", "reason": "x"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(body_text(res).await.contains("不属于"));

    // 未到账申诉至少要有一项联系方式
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/billing/appeals",
            &token,
            Some(json!({"kind": "not_credited", "reason": "没到账"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // 正常提交退款申请
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/billing/appeals",
            &token,
            Some(json!({"kind": "refund_request", "order_no": "TBAAA0001", "reason": "拍错"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let created = body_json(res).await;
    assert_eq!(created["appeal"]["status"], "pending");
    assert_eq!(created["appeal"]["eligible"], true);

    // 我的列表只看到自己的
    let res = send(&t.app, api("GET", "/api/app/billing/appeals", &token, None)).await;
    let mine = body_json(res).await;
    assert_eq!(mine["appeals"].as_array().unwrap().len(), 1);
    let res = send(
        &t.app,
        api("GET", "/api/app/billing/appeals", &token_b, None),
    )
    .await;
    assert_eq!(body_json(res).await["appeals"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn admin_resolves_appeals_and_non_admin_is_rejected() {
    let t = setup().await;
    let (a, token) = setup_tenant(&t, "cc@example.com").await;
    let admin = setup_admin(&t, "root@example.com").await;
    let now = chrono::Utc::now().timestamp();
    let _ = paid_order(&t, a, "TBCCC0001", "paid", Some(now - 1800)).await;
    let _ = paid_order(&t, a, "TBCCC0002", "expired", None).await;
    // 付款申诉对应的交易号必须真实存在于账务记录（P3-5）：预置一条同金额待认领流水
    sqlx::query(
        "INSERT INTO billing_unmatched_transactions \
         (channel, trade_no, amount_cents, trans_dt, other_account, reason, status, created_at, updated_at) \
         VALUES ('alipay_bill', '2026X', 1997, '2026-12-21 08:00:00', 'payer', 'amount_mismatch', 'pending', ?, ?)",
    )
    .bind(now - 600)
    .bind(now - 600)
    .execute(&t.pool)
    .await
    .unwrap();

    // 提交退款申请 + 未到账申诉
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/billing/appeals",
            &token,
            Some(json!({"kind": "refund_request", "order_no": "TBCCC0001", "reason": "不需要"})),
        ),
    )
    .await;
    let refund_id = body_json(res).await["appeal"]["id"].as_i64().unwrap();
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/billing/appeals",
            &token,
            Some(json!({"kind": "not_credited", "order_no": "TBCCC0002", "trade_no": "2026X", "reason": "付款了没开通"})),
        ),
    )
    .await;
    let credit_id = body_json(res).await["appeal"]["id"].as_i64().unwrap();

    // 普通用户不能读管理端申诉列表
    let res = send(
        &t.app,
        api("GET", "/api/app/admin/billing/appeals", &token, None),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // 管理员列表
    let res = send(
        &t.app,
        api(
            "GET",
            "/api/app/admin/billing/appeals?status=pending",
            &admin,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let list = body_json(res).await;
    assert_eq!(list["appeals"].as_array().unwrap().len(), 2);

    // 通过退款申请：订单变 refunded，写退款单与通知
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/admin/billing/appeals/{refund_id}/approve"),
            &admin,
            Some(json!({"note": "核对未使用，全额退"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let done = body_json(res).await;
    assert_eq!(done["appeal"]["status"], "resolved");
    assert!(!done["appeal"]["refund_no"].as_str().unwrap().is_empty());
    let status: String =
        sqlx::query_scalar("SELECT status FROM billing_orders WHERE order_no = 'TBCCC0001'")
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(status, "refunded");

    // 同一个申诉不能重复通过
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/admin/billing/appeals/{refund_id}/approve"),
            &admin,
            Some(json!({"note": "再来一次"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // 通过未到账申诉：补单后订单 paid、有效档位变为 Plus
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/admin/billing/appeals/{credit_id}/approve"),
            &admin,
            Some(json!({"order_no": "TBCCC0002", "note": "核对到账，补单"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let status: String =
        sqlx::query_scalar("SELECT status FROM billing_orders WHERE order_no = 'TBCCC0002'")
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(status, "paid");
    let tier = membership::effective_tier(&t.pool, timerbox_cloud::models::TenantId(a), now + 10)
        .await
        .unwrap();
    assert_eq!(tier, Tier::Plus);

    // 驳回必须说明
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/billing/appeals",
            &token,
            Some(json!({"kind": "not_credited", "trade_no": "T-REJ", "reason": "查一下"})),
        ),
    )
    .await;
    let rej_id = body_json(res).await["appeal"]["id"].as_i64().unwrap();
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/admin/billing/appeals/{rej_id}/reject"),
            &admin,
            Some(json!({"note": ""})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/admin/billing/appeals/{rej_id}/reject"),
            &admin,
            Some(json!({"note": "流水查无此笔"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["appeal"]["status"], "rejected");

    // 审计有记录
    let audit_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM audit WHERE action LIKE 'billing.appeal.%'")
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert!(
        audit_count >= 3,
        "应记录提交/通过/驳回审计，实际 {audit_count}"
    );
}
