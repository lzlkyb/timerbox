//! 方案 §6.3：管理员关联待认领流水时补开已支付订单。
//! 校验原因、流水状态、目标用户、金额匹配（首购价 / 常规价 + 0–99 分偏移），
//! 补开后订单 paid、订阅发放、流水 linked、审计与通知，重复处理被拒。

mod common;

use common::*;
use timerbox_cloud::membership::{self, Tier};
use timerbox_cloud::membership_ops as ops;

async fn tenant(pool: &SqlitePool, email: &str, admin: bool) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO tenants (email,password_hash,plan,is_admin,created_at) VALUES (?, 'x', 'free', ?, 0) RETURNING id",
    )
    .bind(email)
    .bind(i64::from(admin))
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn unmatched(pool: &SqlitePool, trade_no: &str, amount_cents: i64, now: i64) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO billing_unmatched_transactions \
         (channel, trade_no, amount_cents, trans_dt, other_account, type_tag, reason, status, created_at, updated_at) \
         VALUES ('alipay_bill', ?, ?, '2026-12-19 21:48:12', '**辰', '收入', 'unknown', 'pending', ?, ?) RETURNING id",
    )
    .bind(trade_no)
    .bind(amount_cents)
    .bind(now)
    .bind(now)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn reopen_requires_pending_row_reason_and_user_then_settles_once() {
    let t = setup().await;
    let now = chrono::Utc::now().timestamp();
    let uid = t.tenant.0 as i64;
    let row = unmatched(&t.pool, "TXREOPEN1", 690, now).await;

    // 原因必填
    let err = ops::reopen_unmatched_order(&t.pool, "admin", row, uid, Tier::Plus, 1, " ")
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("原因"), "{err}");
    // 免费档 / 非法周期拒绝
    assert!(
        ops::reopen_unmatched_order(&t.pool, "admin", row, uid, Tier::Free, 1, "x")
            .await
            .is_err()
    );
    assert!(
        ops::reopen_unmatched_order(&t.pool, "admin", row, uid, Tier::Plus, 2, "x")
            .await
            .is_err()
    );
    // 流水不存在
    let err = ops::reopen_unmatched_order(&t.pool, "admin", 999_999, uid, Tier::Plus, 1, "x")
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("不存在"), "{err}");
    // 管理员账号不能作为补开目标
    let admin_id = tenant(&t.pool, "boss@example.com", true).await;
    let err = ops::reopen_unmatched_order(&t.pool, "admin", row, admin_id, Tier::Plus, 1, "x")
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("目标用户不存在"), "{err}");
    // 金额对不上（700 分既不匹配首购 190..289，也不匹配常规 690..789）
    let bad = unmatched(&t.pool, "TXREOPEN9", 900, now).await;
    let err = ops::reopen_unmatched_order(&t.pool, "admin", bad, uid, Tier::Plus, 1, "人工核对")
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("金额"), "{err}");

    // 正常补开：690 分 = Plus 月付常规价（无首购记录，但 690 不落在首购区间）
    let order_no = ops::reopen_unmatched_order(
        &t.pool,
        "boss@example.com",
        row,
        uid,
        Tier::Plus,
        1,
        "用户付款时订单已过期，金额一致",
    )
    .await
    .unwrap();
    let order: (String, String, String, i64, i64, String, String) = sqlx::query_as(
        "SELECT status, pay_trade_no, price_kind, pay_cents, list_price_cents, price_version, idem_key \
         FROM billing_orders WHERE order_no = ?",
    )
    .bind(&order_no)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(order.0, "paid");
    assert_eq!(order.1, "TXREOPEN1");
    assert_eq!(order.2, "regular");
    assert_eq!(order.3, 690);
    assert_eq!(order.4, 690);
    assert_eq!(order.5, "v1");
    assert_eq!(order.6, format!("reopen:{row}"));
    // 订阅发放：Plus 有效
    assert_eq!(
        membership::effective_tier(&t.pool, t.tenant, now + 10)
            .await
            .unwrap(),
        Tier::Plus
    );
    let subs: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM subscriptions WHERE tenant_id = ? AND source = 'purchase' AND source_ref = ?",
    )
    .bind(uid)
    .bind(&order_no)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(subs, 1);
    // 流水改记已关联
    let (status, linked, note): (String, String, String) = sqlx::query_as(
        "SELECT status, linked_order_no, note FROM billing_unmatched_transactions WHERE id = ?",
    )
    .bind(row)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(status, "linked");
    assert_eq!(linked, order_no);
    assert!(note.contains("金额一致"));
    // 审计
    let audit: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM audit WHERE action = 'billing.unmatched.reopen'")
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(audit, 1);
    // 到账通知（dedup 按订单幂等）
    let notice: Option<String> =
        sqlx::query_scalar("SELECT title FROM user_notices WHERE tenant_id = ? AND dedup = ?")
            .bind(uid)
            .bind(format!("order:{order_no}"))
            .fetch_optional(&t.pool)
            .await
            .unwrap();
    assert!(notice.is_some());
    // 同一条流水不能补开第二次
    let err = ops::reopen_unmatched_order(&t.pool, "admin", row, uid, Tier::Plus, 1, "再来一次")
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("已处理"), "{err}");
    // 别人不能重复使用同一流水（新租户的未处理流水才可用）
    let other = tenant(&t.pool, "other@example.com", false).await;
    let row2 = unmatched(&t.pool, "TXREOPEN2", 690, now).await;
    ops::reopen_unmatched_order(&t.pool, "admin", row2, other, Tier::Plus, 1, "新用户补开")
        .await
        .unwrap();
}

#[tokio::test]
async fn reopen_matches_first_purchase_price_with_offset_then_regular() {
    let t = setup().await;
    let now = chrono::Utc::now().timestamp();
    let uid = tenant(&t.pool, "first@example.com", false).await;
    // 首购资格未用掉：Plus 月付首购价 190 分 + 37 分唯一偏移 = 227 分
    let row = unmatched(&t.pool, "TXFIRST1", 227, now).await;
    let order_no =
        ops::reopen_unmatched_order(&t.pool, "admin", row, uid, Tier::Plus, 1, "首购价补开")
            .await
            .unwrap();
    let (kind, first_purchase, list, pay): (String, i64, i64, i64) = sqlx::query_as(
        "SELECT price_kind, first_purchase, list_price_cents, pay_cents FROM billing_orders WHERE order_no = ?",
    )
    .bind(&order_no)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(kind, "first");
    assert_eq!(first_purchase, 1);
    assert_eq!(list, 190);
    assert_eq!(pay, 227);

    // 首购资格已用掉：再来一笔 227 分不能再按首购价匹配，也不能按常规价（690..789）
    let row2 = unmatched(&t.pool, "TXFIRST2", 227, now).await;
    let err = ops::reopen_unmatched_order(&t.pool, "admin", row2, uid, Tier::Plus, 1, "再补")
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("金额"), "{err}");

    // 常规价上界 +99 分仍可匹配（690 + 99 = 789）
    let row3 = unmatched(&t.pool, "TXFIRST3", 789, now).await;
    let order3 =
        ops::reopen_unmatched_order(&t.pool, "admin", row3, uid, Tier::Plus, 1, "偏移上界")
            .await
            .unwrap();
    let (kind3, pay3): (String, i64) =
        sqlx::query_as("SELECT price_kind, pay_cents FROM billing_orders WHERE order_no = ?")
            .bind(&order3)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(kind3, "regular");
    assert_eq!(pay3, 789);

    // 超过偏移上界（690 + 100 = 790）拒绝
    let row4 = unmatched(&t.pool, "TXFIRST4", 790, now).await;
    let err = ops::reopen_unmatched_order(&t.pool, "admin", row4, uid, Tier::Plus, 1, "偏移越界")
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("金额"), "{err}");

    // 首购价本身已包含在库里的其他订单时，不再按首购匹配；1 个月以外的周期不享受首购价
    let uid2 = tenant(&t.pool, "first2@example.com", false).await;
    let row5 = unmatched(&t.pool, "TXFIRST5", 190, now).await;
    let order5 =
        ops::reopen_unmatched_order(&t.pool, "admin", row5, uid2, Tier::Plus, 1, "首购无偏移")
            .await
            .unwrap();
    let kind5: String =
        sqlx::query_scalar("SELECT price_kind FROM billing_orders WHERE order_no = ?")
            .bind(&order5)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(kind5, "first");
    // Plus 3 个月常规价 690*3*0.95 = 1966.5 → 1967；1967 不应被当成首购
    let uid3 = tenant(&t.pool, "first3@example.com", false).await;
    let row6 = unmatched(&t.pool, "TXFIRST6", 1967, now).await;
    let order6 =
        ops::reopen_unmatched_order(&t.pool, "admin", row6, uid3, Tier::Plus, 3, "季付补开")
            .await
            .unwrap();
    let (kind6, months6): (String, i64) =
        sqlx::query_as("SELECT price_kind, months FROM billing_orders WHERE order_no = ?")
            .bind(&order6)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(kind6, "regular");
    assert_eq!(months6, 3);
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
    let body: Value = serde_json::from_str(&body_text(res).await).unwrap();
    body["token"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn reopen_route_checks_admin_email_tier_and_duplicate() {
    let t = setup().await;
    let now = chrono::Utc::now().timestamp();
    auth::create_tenant(&t.pool, "boss@example.com", "password-123", true)
        .await
        .unwrap();
    let admin = app_login(&t.app, "boss@example.com", "password-123").await;
    let user = app_login(&t.app, "a@example.com", "password-123").await;
    let row = unmatched(&t.pool, "TXROUTE1", 690, now).await;
    let post = |token: &str, id: i64, body: Value| {
        let token = token.to_string();
        let app = t.app.clone();
        async move {
            send(
                &app,
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/app/admin/billing/unmatched/{id}/reopen"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
        }
    };
    let good =
        json!({"email": "a@example.com", "tier": "plus", "months": 1, "note": "人工核对补开"});

    // 普通用户 403
    let res = post(&user, row, good.clone()).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    // 空邮箱 400
    let res = post(
        &admin,
        row,
        json!({"email": "  ", "tier": "plus", "months": 1, "note": "x"}),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    // 邮箱不存在 400
    let res = post(
        &admin,
        row,
        json!({"email": "nobody@example.com", "tier": "plus", "months": 1, "note": "x"}),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    // 非法套餐 400
    let res = post(
        &admin,
        row,
        json!({"email": "a@example.com", "tier": "gold", "months": 1, "note": "x"}),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    // 不填原因 400
    let res = post(
        &admin,
        row,
        json!({"email": "a@example.com", "tier": "plus", "months": 1, "note": ""}),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // 成功 200：返回订单号，订单已 paid，流水已关联
    let res = post(&admin, row, good.clone()).await;
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value = serde_json::from_str(&body_text(res).await).unwrap();
    assert_eq!(body["ok"], true);
    assert_eq!(body["tier"], "plus");
    assert_eq!(body["months"], 1);
    let order_no = body["order_no"].as_str().unwrap().to_string();
    assert!(order_no.starts_with("TB"));
    let status: String = sqlx::query_scalar("SELECT status FROM billing_orders WHERE order_no = ?")
        .bind(&order_no)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(status, "paid");

    // 同一流水重复补开 400
    let res = post(&admin, row, good).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let err: Value = serde_json::from_str(&body_text(res).await).unwrap();
    assert!(err["error"].as_str().unwrap().contains("已处理"), "{err}");
}
