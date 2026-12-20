//! 第四刀 HTTP 验收：站内通知、兑换码预览/确认、管理端会员路由、首发赠送与新注册赠送。

mod common;

use common::*;
use serde_json::json;
use timerbox_cloud::membership::{self, Tier};
use timerbox_cloud::membership_gifts;
use timerbox_cloud::membership_ops as ops;
use timerbox_cloud::models::TenantId;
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

async fn setup_tenant(t: &T, email: &str) -> (i64, String) {
    let id = auth::create_tenant(&t.pool, email, "password-123", false)
        .await
        .unwrap();
    let token = app_login(&t.app, email, "password-123").await;
    (id.0, token)
}

async fn setup_admin(t: &T, email: &str) -> String {
    let id = auth::create_tenant(&t.pool, email, "password-123", true)
        .await
        .unwrap();
    let _ = id;
    app_login(&t.app, email, "password-123").await
}

#[tokio::test]
async fn notices_list_and_mark_read_are_scoped_to_tenant() {
    let t = setup().await;
    let (a, token_a) = setup_tenant(&t, "na@example.com").await;
    let (b, token_b) = setup_tenant(&t, "nb@example.com").await;
    let now = chrono::Utc::now().timestamp();
    let n1 = timerbox_cloud::notices::create(
        &t.pool,
        a,
        "membership",
        "d1",
        "已为你开通 1 个月 Plus（个人版）",
        "正文一",
        now,
    )
    .await
    .unwrap();
    timerbox_cloud::notices::create(&t.pool, a, "membership", "d2", "标题二", "正文二", now + 1)
        .await
        .unwrap();
    timerbox_cloud::notices::create(&t.pool, b, "membership", "d1", "B 的通知", "正文", now)
        .await
        .unwrap();

    // A 看到自己的 2 条，未读 2；B 看不到 A 的
    let res = send(&t.app, api("GET", "/api/app/notices", &token_a, None)).await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_json(res).await;
    assert_eq!(body["unread"], 2);
    let list = body["notices"].as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0]["title"], "标题二", "新到旧");
    assert!(list[0]["read_at"].is_null());

    // B 冒充 A 的通知 id 标记已读：不能改到 A 的记录
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/notices/{n1}/read"),
            &token_b,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["changed"], false);
    let res = send(&t.app, api("GET", "/api/app/notices", &token_a, None)).await;
    assert_eq!(body_json(res).await["unread"], 2, "A 的通知不应被 B 改掉");

    // A 标已读：未读变 1；重复标记幂等
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/notices/{n1}/read"),
            &token_a,
            None,
        ),
    )
    .await;
    let v = body_json(res).await;
    assert_eq!(v["changed"], true);
    assert_eq!(v["unread"], 1);
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/notices/{n1}/read"),
            &token_a,
            None,
        ),
    )
    .await;
    assert_eq!(body_json(res).await["unread"], 1);

    // 全部已读
    let res = send(
        &t.app,
        api("POST", "/api/app/notices/read-all", &token_a, None),
    )
    .await;
    assert_eq!(body_json(res).await["unread"], 0);
    let res = send(&t.app, api("GET", "/api/app/notices", &token_a, None)).await;
    assert_eq!(body_json(res).await["unread"], 0);
}

#[tokio::test]
async fn redeem_preview_does_not_consume_and_redeem_credits_once() {
    let t = setup().await;
    let (id, token) = setup_tenant(&t, "redeem@example.com").await;
    let now = chrono::Utc::now().timestamp();
    let codes = ops::create_code_batch(
        &t.pool,
        ops::CodeBatch {
            operator: "admin@example.com",
            tier: Tier::Plus,
            months: 1,
            days: 0,
            count: 1,
            expires_at: now + 3600,
            note: "",
        },
    )
    .await
    .unwrap();
    let code = &codes[0];

    // 预览：不占用代码
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/membership/redeem/preview",
            &token,
            Some(json!({"code": code})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let p = body_json(res).await;
    assert_eq!(p["tier"], "plus");
    assert_eq!(p["name"], "Plus");
    assert_eq!(p["months"], 1);
    assert_eq!(p["already_redeemed"], false);
    assert!(p["current_period_end"].is_null());
    let new_end = p["new_period_end"].as_i64().unwrap();
    assert!(new_end > now);
    let status_in_code: String = sqlx::query_scalar(
        "SELECT status FROM membership_codes WHERE batch = '' OR batch IS NOT NULL",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(status_in_code, "unused", "预览不能消费代码");

    // 确认：到账 + 站内通知
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/membership/redeem",
            &token,
            Some(json!({"code": code})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let done = body_json(res).await;
    assert_eq!(done["already_redeemed"], false);
    assert_eq!(done["new_period_end"].as_i64().unwrap(), new_end);
    assert_eq!(
        membership::effective_tier(&t.pool, TenantId(id), chrono::Utc::now().timestamp() + 10)
            .await
            .unwrap(),
        Tier::Plus
    );
    let res = send(&t.app, api("GET", "/api/app/notices", &token, None)).await;
    let notices = body_json(res).await;
    let list = notices["notices"].as_array().unwrap();
    assert_eq!(list.len(), 1, "兑换到账写一条站内通知");
    assert!(list[0]["title"].as_str().unwrap().contains("兑换码已到账"));
    assert_eq!(notices["unread"], 1);

    // 同一用户重试同一码：幂等返回原结果，不二次加时长、不重复通知
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/membership/redeem",
            &token,
            Some(json!({"code": code})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["already_redeemed"], true);
    let subs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM subscriptions WHERE tenant_id = ?")
        .bind(id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(subs, 1);
    let res = send(&t.app, api("GET", "/api/app/notices", &token, None)).await;
    assert_eq!(body_json(res).await["notices"].as_array().unwrap().len(), 1);

    // 不存在的码：400 + 稳定中文说明
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/membership/redeem",
            &token,
            Some(json!({"code": "NOPE-NOPE-NOPE"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(
        body_json(res).await["error"]
            .as_str()
            .unwrap()
            .contains("不存在")
    );
}

#[tokio::test]
async fn admin_membership_routes_require_admin_and_drive_ops() {
    let t = setup().await;
    let (_id, user_token) = setup_tenant(&t, "plain@example.com").await;
    let admin_token = setup_admin(&t, "boss@example.com").await;

    // 普通用户：403
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/membership/codes",
            &user_token,
            Some(json!({"tier": "plus", "months": 1, "count": 1})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let res = send(
        &t.app,
        api("GET", "/api/app/admin/billing/orders", &user_token, None),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // 生成兑换码：原码只返回一次，列表里只有前缀
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/membership/codes",
            &admin_token,
            Some(json!({"tier": "starter", "months": 1, "count": 2, "note": "测试批次"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let created = body_json(res).await;
    let codes: Vec<String> = created["codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_string())
        .collect();
    assert_eq!(codes.len(), 2);

    let res = send(
        &t.app,
        api("GET", "/api/app/admin/membership/codes", &admin_token, None),
    )
    .await;
    let listed = body_json(res).await;
    let rows = listed["codes"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(listed["summary"]["unused"], 2);
    let text = listed.to_string();
    for c in &codes {
        assert!(!text.contains(c), "列表不能出现原码");
    }
    let prefix = rows[0]["id"].as_str().unwrap().to_string();
    assert_eq!(prefix.len(), 12);

    // 停用一枚未兑换的码
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/membership/codes/disable",
            &admin_token,
            Some(json!({"id": prefix})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["disabled"], 1);

    // 批量赠送：幂等
    let (uid,) = {
        let id: Option<(i64,)> =
            sqlx::query_as("SELECT id FROM tenants WHERE email = 'plain@example.com'")
                .fetch_optional(&t.pool)
                .await
                .unwrap();
        id.unwrap()
    };
    let body = json!({
        "batch_key": "incident_2026_12_20",
        "tier": "starter",
        "days": 3,
        "months": 0,
        "tenant_ids": [uid],
        "reason": "区域性故障补偿 3 天 Starter"
    });
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/membership/grants",
            &admin_token,
            Some(body.clone()),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let first = body_json(res).await;
    assert_eq!(first["granted"], 1);
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/membership/grants",
            &admin_token,
            Some(body),
        ),
    )
    .await;
    assert_eq!(body_json(res).await["skipped"], 1, "重跑同一批次不重复发放");

    // 不填原因：400
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/membership/grants",
            &admin_token,
            Some(json!({"batch_key": "x", "tier": "plus", "months": 1, "tenant_ids": [uid], "reason": ""})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // 订单列表 / 待认领列表可查
    let res = send(
        &t.app,
        api(
            "GET",
            "/api/app/admin/billing/orders?q=boss",
            &admin_token,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(
        body_json(res).await["orders"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let res = send(
        &t.app,
        api(
            "GET",
            "/api/app/admin/billing/unmatched",
            &admin_token,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(
        body_json(res).await["unmatched"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // 会员开关：打开后 overview 带 business / membership_enabled
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/membership/settings",
            &admin_token,
            Some(json!({"enabled": true})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let res = send(
        &t.app,
        api("GET", "/api/app/admin/overview", &admin_token, None),
    )
    .await;
    let ov = body_json(res).await;
    assert_eq!(ov["membership_enabled"], true);
    assert!(ov["business"]["plan_counts"].is_array());
    let plain = ov["tenants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["email"] == "plain@example.com")
        .unwrap();
    assert_eq!(plain["tier"], "starter", "管理端租户列表带有效档位");
    assert!(plain["current_period_end"].as_i64().is_some());
}

#[tokio::test]
async fn launch_gift_grants_old_users_once_and_registration_gift_needs_switch() {
    let t = setup().await;
    let now = chrono::Utc::now().timestamp();
    // 三个老用户（正常 / 停用 / 管理员）+ 一个测试邮箱 + 一个后来注册的新用户
    let normal = auth::create_tenant(&t.pool, "old@mail.test", "password-123", false)
        .await
        .unwrap();
    let disabled = auth::create_tenant(&t.pool, "off@mail.test", "password-123", false)
        .await
        .unwrap();
    sqlx::query("UPDATE tenants SET status = 'disabled' WHERE id = ?")
        .bind(disabled.0)
        .execute(&t.pool)
        .await
        .unwrap();
    let admin = auth::create_tenant(&t.pool, "admin2@mail.test", "password-123", true)
        .await
        .unwrap();
    let fake = auth::create_tenant(&t.pool, "tester@example.com", "password-123", false)
        .await
        .unwrap();
    // 活动生效时间取 now；把「老用户」的注册时间拨到生效之前，后面的新用户才落在生效之后
    settings::set(&t.pool, membership_gifts::LAUNCH_CUTOFF, &now.to_string())
        .await
        .unwrap();
    for id in [normal.0, disabled.0, admin.0, fake.0] {
        sqlx::query("UPDATE tenants SET created_at = ? WHERE id = ?")
            .bind(now - 3600)
            .bind(id)
            .execute(&t.pool)
            .await
            .unwrap();
    }
    // setup() 里的默认租户 a@example.com 是测试邮箱，不参与

    // 预览：不发放，只给名单
    let preview = membership_gifts::run_launch_gift(&t.pool, "admin2@mail.test", now, true)
        .await
        .unwrap();
    assert!(preview.dry_run);
    assert!(preview.eligible.contains(&normal.0), "正常老用户参与");
    assert!(!preview.eligible.contains(&disabled.0), "已封禁不参与");
    assert!(!preview.eligible.contains(&admin.0), "管理员不参与");
    assert!(!preview.eligible.contains(&fake.0), "测试邮箱不参与");
    let subs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM subscriptions")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(subs, 0, "预览不发放");

    // 执行：老用户拿 1 个月 Plus + 站内通知；活动生效时间固定
    let done = membership_gifts::run_launch_gift(&t.pool, "admin2@mail.test", now, false)
        .await
        .unwrap();
    assert_eq!(done.granted, preview.eligible.len());
    assert_eq!(done.skipped, 0);
    assert_eq!(
        membership::effective_tier(&t.pool, normal, chrono::Utc::now().timestamp() + 10)
            .await
            .unwrap(),
        Tier::Plus
    );
    let title: String = sqlx::query_scalar(
        "SELECT title FROM user_notices WHERE tenant_id = ? AND kind = 'membership'",
    )
    .bind(normal.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert!(title.contains("Plus"), "{title}");
    let cutoff: String = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
        .bind(membership_gifts::LAUNCH_CUTOFF)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(
        cutoff,
        now.to_string(),
        "活动生效时间固定（已有值不被重写）"
    );

    // 重跑：全部已发过，不重复加时长
    let rerun = membership_gifts::run_launch_gift(&t.pool, "admin2@mail.test", now + 60, false)
        .await
        .unwrap();
    assert_eq!(rerun.granted, 0);
    assert!(rerun.already_granted >= 1);
    let ends: Vec<i64> =
        sqlx::query_scalar("SELECT ends_at FROM subscriptions WHERE tenant_id = ? ORDER BY id")
            .bind(normal.0)
            .fetch_all(&t.pool)
            .await
            .unwrap();
    assert_eq!(ends.len(), 1, "重跑不叠加订阅");

    // 活动之后注册的新用户：不进首发名单，而由注册流程赠 1 个月 Starter（开关打开时）
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    settings::set(&t.pool, settings::REGISTRATION, "open")
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO email_codes (email, code_hash, expires_at, created_at, attempts) \
         VALUES ('fresh@mail.test', ?, ?, ?, 0)",
    )
    .bind(auth::token_hash("445566"))
    .bind(now + 600)
    .bind(now)
    .execute(&t.pool)
    .await
    .unwrap();
    let res = send(
        &t.app,
        Request::builder()
            .method("POST")
            .uri("/api/app/register")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "email": "fresh@mail.test",
                    "code": "445566",
                    "password": "password-123",
                    "terms": true,
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let fresh_token = body_json(res).await["token"].as_str().unwrap().to_string();
    let fresh: (i64,) = sqlx::query_as("SELECT id FROM tenants WHERE email = 'fresh@mail.test'")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(
        membership::effective_tier(
            &t.pool,
            TenantId(fresh.0),
            chrono::Utc::now().timestamp() + 10
        )
        .await
        .unwrap(),
        Tier::Starter,
        "新注册用户获赠 1 个月 Starter"
    );
    let grant: (String, String, i64) =
        sqlx::query_as("SELECT batch_key, tier, months FROM membership_grants WHERE tenant_id = ?")
            .bind(fresh.0)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(
        (grant.0.as_str(), grant.1.as_str(), grant.2),
        (membership_gifts::REGISTER_BATCH, "starter", 1)
    );
    // 新用户的通知：注册福利文案
    let res = send(&t.app, api("GET", "/api/app/notices", &fresh_token, None)).await;
    let notices = body_json(res).await;
    let list = notices["notices"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert!(
        list[0]["title"].as_str().unwrap().contains("已赠送")
            && list[0]["title"].as_str().unwrap().contains("Starter"),
        "{}",
        list[0]["title"]
    );
    assert!(list[0]["body"].as_str().unwrap().contains("新用户注册福利"));
    let res = send(&t.app, api("GET", "/api/app/dashboard", &fresh_token, None)).await;
    assert_eq!(body_json(res).await["membership"]["tier"], "starter");

    // 新用户不在老用户首发名单里
    let preview2 = membership_gifts::run_launch_gift(&t.pool, "admin2@mail.test", now + 120, true)
        .await
        .unwrap();
    assert!(!preview2.eligible.contains(&fresh.0));
}

#[tokio::test]
async fn expiry_reminder_is_idempotent_and_deduped() {
    let t = setup().await;
    let now = chrono::Utc::now().timestamp();
    let (id, _token) = setup_tenant(&t, "exp@example.com").await;
    // 3 天后到期的 Plus 订阅
    sqlx::query(
        "INSERT INTO subscriptions (tenant_id, tier, status, source, source_ref, starts_at, ends_at, created_at) \
         VALUES (?, 'plus', 'active', 'grant', 'g1', ?, ?, ?)",
    )
    .bind(id)
    .bind(now - 100)
    .bind(now + 3 * 86_400)
    .bind(now)
    .execute(&t.pool)
    .await
    .unwrap();
    let n = timerbox_cloud::membership_notify::sync_expiry(&t.pool, now)
        .await
        .unwrap();
    assert_eq!(n, 1);
    // 再跑一次：同一到期时间同一档位，不重复
    let n = timerbox_cloud::membership_notify::sync_expiry(&t.pool, now + 60)
        .await
        .unwrap();
    assert_eq!(n, 0);
    let (title, body): (String, String) = sqlx::query_as(
        "SELECT title, body FROM user_notices WHERE tenant_id = ? AND kind = 'expiry'",
    )
    .bind(id)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert!(title.contains("Plus"), "{title}");
    assert!(title.contains("3 天"), "{title}");
    assert!(body.contains("到期不自动扣款"), "{body}");
}

#[tokio::test]
async fn order_payment_writes_notice_once_and_first_purchase_is_released_on_expiry() {
    let t = setup().await;
    let now = chrono::Utc::now().timestamp();
    let (id, _token) = setup_tenant(&t, "buyer@example.com").await;
    let tenant = TenantId(id);
    // 首单未支付就过期：过期后首购资格应恢复
    let stale = timerbox_cloud::billing::create_order(
        &t.pool,
        tenant,
        Tier::Plus,
        1,
        "k-stale",
        now - 3600,
    )
    .await
    .unwrap();
    assert_eq!(stale.price_kind, "first");
    timerbox_cloud::billing::expire_orders(&t.pool, now)
        .await
        .unwrap();
    let fresh =
        timerbox_cloud::billing::create_order(&t.pool, tenant, Tier::Plus, 1, "k-fresh", now)
            .await
            .unwrap();
    assert_eq!(fresh.price_kind, "first", "未支付过期不消耗首购资格");

    // 模拟支付成功：查账结算 + 站内通知
    let pay_yuan = format!("{}.{:02}", fresh.pay_cents / 100, fresh.pay_cents % 100);
    let bj = chrono::DateTime::from_timestamp(now + 30, 0)
        .unwrap()
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let txn = timerbox_cloud::billing::BillTxn {
        account_log_id: "log-buy".into(),
        alipay_order_no: "2026122023001456151613130001".into(),
        merchant_order_no: String::new(),
        direction: "收入".into(),
        trans_amount: pay_yuan,
        trans_dt: bj,
        other_account: "**冰(784***@qq.com)".into(),
        type_tag: "交易".into(),
    };
    let outcome = timerbox_cloud::billing::process_transaction(&t.pool, &txn, now + 60)
        .await
        .unwrap();
    assert_eq!(
        outcome,
        timerbox_cloud::billing::MatchOutcome::Paid(fresh.order_no.clone())
    );
    let notices: Vec<(String, String)> = sqlx::query_as(
        "SELECT title, body FROM user_notices WHERE tenant_id = ? AND kind = 'membership'",
    )
    .bind(id)
    .fetch_all(&t.pool)
    .await
    .unwrap();
    assert_eq!(notices.len(), 1);
    assert!(
        notices[0].0.contains("Plus") && notices[0].0.contains("已开通"),
        "{}",
        notices[0].0
    );
    assert!(notices[0].1.contains(&fresh.order_no), "{}", notices[0].1);
    // 重复处理同一交易：不重复结算、不重复通知
    let dup = timerbox_cloud::billing::process_transaction(&t.pool, &txn, now + 90)
        .await
        .unwrap();
    assert_eq!(dup, timerbox_cloud::billing::MatchOutcome::Duplicate);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_notices WHERE tenant_id = ?")
        .bind(id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(count, 1);
}
