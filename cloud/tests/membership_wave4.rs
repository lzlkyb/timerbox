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

async fn seed_tasks(pool: &SqlitePool, tenant_id: i64, device_id: i64, n: i64) {
    sqlx::query(
        "INSERT INTO devices (id, tenant_id, name, token_hash, created_at) VALUES (?, ?, 'pc', ?, 0)",
    )
    .bind(device_id)
    .bind(tenant_id)
    .bind(format!("dev-{device_id}-{tenant_id}"))
    .execute(pool)
    .await
    .unwrap();
    for i in 0..n {
        sqlx::query(
            "INSERT INTO tasks (tenant_id, device_id, local_id, kind, name, executor, enabled, schedule_json, created_at, updated_at) \
             VALUES (?, ?, ?, 'zepp-step', ?, 'cloud', 1, '{}', 0, 0)",
        )
        .bind(tenant_id)
        .bind(device_id)
        .bind(format!("t{i}"))
        .bind(format!("任务{i}"))
        .execute(pool)
        .await
        .unwrap();
    }
}

async fn seed_accounts(pool: &SqlitePool, tenant_id: i64, device_id: i64, n: i64) {
    for i in 0..n {
        sqlx::query(
            "INSERT INTO credentials (tenant_id, device_id, kind, subject, ciphertext, key_version, fingerprint, label, origin, created_at) \
             VALUES (?, ?, 'zepp-account', ?, X'00', 1, ?, '', '', 0)",
        )
        .bind(tenant_id)
        .bind(device_id)
        .bind(format!("s{i}"))
        .bind(format!("f{i}"))
        .execute(pool)
        .await
        .unwrap();
    }
}

async fn seed_subscription(pool: &SqlitePool, tenant_id: i64, tier: &str, ends_at: i64, now: i64) {
    sqlx::query(
        "INSERT INTO subscriptions (tenant_id, tier, status, source, source_ref, starts_at, ends_at, created_at) \
         VALUES (?, ?, 'active', 'grant', ?, ?, ?, ?)",
    )
    .bind(tenant_id)
    .bind(tier)
    .bind(format!("seed-{tenant_id}-{tier}-{ends_at}"))
    .bind(now - 100)
    .bind(ends_at)
    .bind(now)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn admin_suspend_and_resume_membership_flow() {
    let t = setup().await;
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    let admin_token = setup_admin(&t, "boss@example.com").await;
    let (id, user_token) = setup_tenant(&t, "sus@example.com").await;
    let (other_id, other_token) = setup_tenant(&t, "other@example.com").await;
    let now = chrono::Utc::now().timestamp();
    seed_tasks(&t.pool, id, 1, 3).await;
    seed_tasks(&t.pool, other_id, 2, 1).await;
    seed_subscription(&t.pool, id, "plus", now + 20 * 86_400, now).await;
    seed_subscription(&t.pool, other_id, "plus", now + 20 * 86_400, now).await;

    // 普通用户不能调
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/membership/suspend",
            &user_token,
            Some(json!({"tenant_id": id, "suspended": true, "note": "x"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // 必须填写原因
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/membership/suspend",
            &admin_token,
            Some(json!({"tenant_id": id, "suspended": true, "note": "  "})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // 暂停：Plus → Free，超出的 2 个任务暂停
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/membership/suspend",
            &admin_token,
            Some(json!({"tenant_id": id, "suspended": true, "note": "风控核查"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_json(res).await;
    assert_eq!(body["suspended"], true);
    assert_eq!(body["changed"], 1);
    assert_eq!(body["tier"], "free");
    assert_eq!(body["paused_tasks"], 2);
    let paused: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM tasks WHERE tenant_id = ? AND paused = 1")
            .bind(id)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(paused, 2);
    // 跨租户：另一个租户不受影响
    let other_paused: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM tasks WHERE tenant_id = ? AND paused = 1")
            .bind(other_id)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(other_paused, 0);

    // 会员中心状态说明
    let res = send(&t.app, api("GET", "/api/app/membership", &user_token, None)).await;
    let st = body_json(res).await;
    assert_eq!(st["tier"], "free");
    assert_eq!(st["suspended"], true);
    assert!(st["suspended_note"].as_str().unwrap().contains("风控核查"));
    assert!(st["suspended_until"].as_i64().unwrap() > now);
    assert_eq!(st["suspended_tier"], "plus");
    // 另一个租户看不到暂停
    let res = send(
        &t.app,
        api("GET", "/api/app/membership", &other_token, None),
    )
    .await;
    assert_eq!(body_json(res).await["suspended"], false);

    // 站内通知带原因
    let res = send(&t.app, api("GET", "/api/app/notices", &user_token, None)).await;
    let notices = body_json(res).await;
    let list = notices["notices"].as_array().unwrap();
    let susp = list
        .iter()
        .find(|n| n["title"] == "会员权益已被暂停")
        .expect("应有暂停通知");
    assert!(susp["body"].as_str().unwrap().contains("风控核查"));

    // 重复暂停幂等：不重复写通知/流水
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/membership/suspend",
            &admin_token,
            Some(json!({"tenant_id": id, "suspended": true, "note": "风控核查"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_json(res).await;
    assert_eq!(body["changed"], 0);
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_notices WHERE tenant_id = ? AND title = '会员权益已被暂停'",
    )
    .bind(id)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(n, 1);

    // 审计记录
    let audits: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit WHERE tenant_id = ? AND action = 'membership.suspend' AND actor = 'boss@example.com'",
    )
    .bind(id)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(audits, 1);

    // 恢复：回到 Plus，2 个任务解除暂停
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/membership/suspend",
            &admin_token,
            Some(json!({"tenant_id": id, "suspended": false, "note": "核查无误"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_json(res).await;
    assert_eq!(body["suspended"], false);
    assert_eq!(body["changed"], 1);
    assert_eq!(body["tier"], "plus");
    assert_eq!(body["resumed_tasks"], 2);
    assert!(body["ends_at"].as_i64().is_some());
    let paused: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM tasks WHERE tenant_id = ? AND paused = 1")
            .bind(id)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(paused, 0);
    let res = send(&t.app, api("GET", "/api/app/membership", &user_token, None)).await;
    let st = body_json(res).await;
    assert_eq!(st["tier"], "plus");
    assert_eq!(st["suspended"], false);

    // 重复恢复幂等
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/membership/suspend",
            &admin_token,
            Some(json!({"tenant_id": id, "suspended": false, "note": "核查无误"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["changed"], 0);

    // 不存在的租户
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/membership/suspend",
            &admin_token,
            Some(json!({"tenant_id": 999_999, "suspended": true, "note": "x"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // 管理端概览标注暂停状态
    send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/membership/suspend",
            &admin_token,
            Some(json!({"tenant_id": id, "suspended": true, "note": "再次暂停"})),
        ),
    )
    .await;
    let res = send(
        &t.app,
        api("GET", "/api/app/admin/overview", &admin_token, None),
    )
    .await;
    let overview = body_json(res).await;
    let tenants = overview["tenants"].as_array().unwrap();
    let row = tenants.iter().find(|t| t["id"] == id).unwrap();
    assert_eq!(row["suspended"], true);
    let other = tenants.iter().find(|t| t["id"] == other_id).unwrap();
    assert_eq!(other["suspended"], false);
}

#[tokio::test]
async fn expiry_reminder_and_state_show_affected_tasks_and_accounts() {
    let t = setup().await;
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    let now = chrono::Utc::now().timestamp();
    let (id, _token) = setup_tenant(&t, "impact@example.com").await;
    seed_tasks(&t.pool, id, 1, 3).await;
    seed_accounts(&t.pool, id, 1, 4).await;
    seed_subscription(&t.pool, id, "plus", now + 3 * 86_400, now).await;

    // 降级状态：到期后按 Free（1 任务 / 3 账号）核算
    let st = timerbox_cloud::membership_downgrade::state(&t.pool, TenantId(id), now)
        .await
        .unwrap();
    assert_eq!(st.limit_tasks, 15, "当前档位仍是 Plus");
    assert_eq!(st.expiry_tier, "free");
    assert_eq!(st.expiry_limit_tasks, 1);
    assert_eq!(st.expiry_limit_accounts, 3);
    assert_eq!(st.expiry_will_pause, 2);
    assert_eq!(st.expiry_accounts, 4);
    assert_eq!(st.expiry_affected_accounts, 1);
    assert_eq!(
        timerbox_cloud::membership_downgrade::affected_count(&t.pool, TenantId(id), now)
            .await
            .unwrap(),
        2
    );

    // 到期提醒文案与界面同口径：超出 2 个任务、1 个账号
    let n = timerbox_cloud::membership_notify::sync_expiry(&t.pool, now)
        .await
        .unwrap();
    assert_eq!(n, 1);
    let (title, body): (String, String) = sqlx::query_as(
        "SELECT title, body FROM user_notices WHERE tenant_id = ? AND kind = 'expiry'",
    )
    .bind(id)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert!(title.contains("Plus"), "{title}");
    assert!(body.contains("3 个云端任务"), "{body}");
    assert!(body.contains("超出上限 2 个"), "{body}");
    assert!(body.contains("4 个云端账号"), "{body}");
    assert!(body.contains("超出上限 1 个"), "{body}");
    // 快照 JSON 里也带到期影响字段
    let v = serde_json::to_value(&st).unwrap();
    assert_eq!(v["expiry_will_pause"], 2);
    assert_eq!(v["expiry_affected_accounts"], 1);
}

#[tokio::test]
async fn paid_expiry_preview_and_reminder_use_the_remaining_trial_quota() {
    let t = setup().await;
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    let now = chrono::Utc::now().timestamp();
    let (id, _) = setup_tenant(&t, "trial-after-paid@example.com").await;
    let trial = timerbox_cloud::trial::Policy::default();
    timerbox_cloud::trial::configure(&t.pool, "admin", trial.clone(), now)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO cloud_trials (tenant_id, kind, starts_at, ends_at, terms) \
         VALUES (?, 'trial', ?, ?, ?)",
    )
    .bind(id)
    .bind(now)
    .bind(now + 2 * 86_400)
    .bind(serde_json::to_string(&trial).unwrap())
    .execute(&t.pool)
    .await
    .unwrap();
    seed_subscription(&t.pool, id, "plus", now + 3600, now).await;
    seed_tasks(&t.pool, id, 1, 4).await;

    let st = timerbox_cloud::membership_downgrade::state(&t.pool, TenantId(id), now)
        .await
        .unwrap();
    assert_eq!(st.expiry_limit_tasks, trial.tasks);
    assert_eq!(st.expiry_will_pause, 1);
    assert_eq!(
        timerbox_cloud::membership_notify::sync_expiry(&t.pool, now)
            .await
            .unwrap(),
        1
    );
    let body: String =
        sqlx::query_scalar("SELECT body FROM user_notices WHERE tenant_id=? AND kind='expiry'")
            .bind(id)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert!(
        body.contains("3 个云端任务 / 3 个账号 / 每日 15 次执行"),
        "{body}"
    );
    assert!(body.contains("超出上限 1 个"), "{body}");
}

#[tokio::test]
async fn expiry_notices_offer_local_execution_when_no_cloud_tasks_can_be_kept() {
    let t = setup().await;
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    let now = chrono::Utc::now().timestamp();
    let (id, _) = setup_tenant(&t, "zero-expiry@example.com").await;
    let end = now + 3600;
    seed_subscription(&t.pool, id, "plus", end, now).await;
    seed_tasks(&t.pool, id, 1, 2).await;
    timerbox_cloud::trial::configure(&t.pool, "admin", Default::default(), now)
        .await
        .unwrap();

    for ts in [now, end + 1] {
        assert_eq!(
            timerbox_cloud::membership_notify::sync_expiry(&t.pool, ts)
                .await
                .unwrap(),
            1
        );
    }
    let bodies: Vec<String> = sqlx::query_scalar(
        "SELECT body FROM user_notices WHERE tenant_id=? AND kind='expiry' ORDER BY id",
    )
    .bind(id)
    .fetch_all(&t.pool)
    .await
    .unwrap();
    assert_eq!(bodies.len(), 2);
    assert!(bodies[0].contains("2 个云端任务到期后都会暂停"));
    assert!(bodies[1].contains("云端任务将暂停"));
    for body in bodies {
        assert!(body.contains("切回本地"), "{body}");
        assert!(!body.contains("选择保留"), "{body}");
    }
}

#[tokio::test]
async fn code_batch_admin_routes_and_restrictions_flow() {
    let t = setup().await;
    let admin = setup_admin(&t, "codes-admin@example.com").await;
    let (user_b, token_b) = setup_tenant(&t, "codeb@example.com").await;
    let (_user_a, token_a) = setup_tenant(&t, "codea@example.com").await;

    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/membership/codes",
            &admin,
            Some(json!({
                "tier": "plus",
                "months": 1,
                "days": 0,
                "count": 2,
                "expires_at": 0,
                "note": "合作方专用",
                "allowed_email": "CodeB@Example.com",
                "per_user_limit": 1,
                "user_days_cap": 60
            })),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let created = body_json(res).await;
    let codes: Vec<String> = created["codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    assert_eq!(codes.len(), 2);
    let batch_id = created["batch_id"].as_i64().unwrap();
    assert!(batch_id > 0);
    assert_eq!(created["batch"]["allowed_email"], "codeb@example.com");
    assert_eq!(created["batch"]["allowed_tenant_id"], user_b);
    assert_eq!(created["batch"]["note"], "合作方专用");
    assert_eq!(created["batch"]["per_user_limit"], 1);
    assert_eq!(created["batch"]["user_days_cap"], 60);

    // 非指定用户预览被拒
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/membership/redeem/preview",
            &token_a,
            Some(json!({"code": codes[0]})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(
        body_json(res).await["error"]
            .as_str()
            .unwrap()
            .contains("仅限指定用户")
    );

    // 指定用户兑换成功；同批次第二张被每人次数拦下
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/membership/redeem",
            &token_b,
            Some(json!({"code": codes[0]})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["already_redeemed"], false);
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/membership/redeem",
            &token_b,
            Some(json!({"code": codes[1]})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(
        body_json(res).await["error"]
            .as_str()
            .unwrap()
            .contains("每人最多兑换 1 次")
    );

    // 批次列表与详情：使用统计与兑换名单；详情不含原码
    let res = send(
        &t.app,
        api(
            "GET",
            "/api/app/admin/membership/code-batches",
            &admin,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let list = body_json(res).await;
    let row = list["batches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["id"] == batch_id)
        .unwrap();
    assert_eq!(row["used"], 1);
    assert_eq!(row["unused"], 1);

    let res = send(
        &t.app,
        api(
            "GET",
            &format!("/api/app/admin/membership/code-batches/{batch_id}"),
            &admin,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let detail = body_json(res).await;
    assert_eq!(detail["codes"].as_array().unwrap().len(), 2);
    assert_eq!(detail["redemptions"].as_array().unwrap().len(), 1);
    assert_eq!(detail["redemptions"][0]["email"], "codeb@example.com");
    assert!(!detail.to_string().contains(&codes[0]));

    // 普通用户不能读批次
    let res = send(
        &t.app,
        api(
            "GET",
            "/api/app/admin/membership/code-batches",
            &token_b,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // 停用批次：未兑换的码失效
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/admin/membership/code-batches/{batch_id}/disable"),
            &admin,
            Some(json!({"note": "活动结束"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["disabled"], 1);
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/membership/redeem/preview",
            &token_b,
            Some(json!({"code": codes[1]})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(
        body_json(res).await["error"]
            .as_str()
            .unwrap()
            .contains("停用")
    );
}

#[tokio::test]
async fn redeem_preview_shows_pending_period_start_when_queueing_behind_max() {
    let t = setup().await;
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    let admin = setup_admin(&t, "queue-admin@example.com").await;
    let (id, token) = setup_tenant(&t, "queue@example.com").await;
    let now = chrono::Utc::now().timestamp();
    let max_end = now + 30 * 86_400;
    seed_subscription(&t.pool, id, "max", max_end, now).await;

    // 管理员生成一张 Plus 1 个月兑换码
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/membership/codes",
            &admin,
            Some(json!({
                "tier": "plus",
                "months": 1,
                "days": 0,
                "count": 1,
                "expires_at": 0,
                "note": "排队测试"
            })),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let created = body_json(res).await;
    let code = created["codes"][0].as_str().unwrap().to_string();

    // Max 有效期内预览 Plus：显示当前 Max 到期与 Plus 待生效开始时间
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
    let preview = body_json(res).await;
    assert_eq!(preview["current_period_end"], max_end);
    assert_eq!(preview["start_at"], max_end, "Plus 排在 Max 之后生效");
    assert!(preview["new_period_end"].as_i64().unwrap() > max_end);
    let pending = preview["pending_periods"].as_array().unwrap();
    assert_eq!(pending.len(), 1, "{pending:?}");
    assert_eq!(pending[0]["tier"], "plus");
    assert_eq!(pending[0]["tier_name"], "Plus");
    assert_eq!(pending[0]["starts_at"], max_end);
    assert_eq!(pending[0]["ends_at"], preview["new_period_end"]);
    assert_eq!(pending[0]["source"], "code");

    // 确认兑换：返回同样开始时间；Max 到期日不被缩短，Plus 待生效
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
    let redeemed = body_json(res).await;
    assert_eq!(redeemed["start_at"], max_end);
    assert_eq!(redeemed["new_period_end"], preview["new_period_end"]);
    assert_eq!(redeemed["already_redeemed"], false);
    assert_eq!(redeemed["pending_periods"].as_array().unwrap().len(), 1);

    // 会员状态列出当前段与待生效段，当前档位仍是 Max
    let res = send(&t.app, api("GET", "/api/app/membership", &token, None)).await;
    assert_eq!(res.status(), StatusCode::OK);
    let status = body_json(res).await;
    assert_eq!(status["tier"], "max");
    assert_eq!(
        status["current_period_end"], max_end,
        "当前套餐到期日为 Max 的到期时间"
    );
    let periods = status["periods"].as_array().unwrap();
    assert_eq!(periods.len(), 2, "{periods:?}");
    assert_eq!(periods[0]["tier"], "max");
    assert_eq!(periods[0]["pending"], false);
    assert_eq!(periods[1]["tier"], "plus");
    assert_eq!(periods[1]["pending"], true);
    assert_eq!(periods[1]["starts_at"], max_end);
    assert_eq!(periods[1]["ends_at"], preview["new_period_end"]);
    assert_eq!(periods[1]["source"], "code");
}

#[tokio::test]
async fn business_stats_conversion_renewal_and_capacity_are_scoped() {
    let t = setup().await;
    let now = chrono::Utc::now().timestamp();
    let from = now - 30 * 86_400;

    async fn add_tenant(
        pool: &SqlitePool,
        email: &str,
        plan: &str,
        created_at: i64,
        is_admin: bool,
    ) -> i64 {
        sqlx::query_scalar(
            "INSERT INTO tenants (email, password_hash, plan, created_at, is_admin) VALUES (?, 'x', ?, ?, ?) RETURNING id",
        )
        .bind(email)
        .bind(plan)
        .bind(created_at)
        .bind(i64::from(is_admin))
        .fetch_one(pool)
        .await
        .unwrap()
    }
    async fn add_order(pool: &SqlitePool, no: &str, tenant: i64, paid_at: i64) {
        sqlx::query(
            "INSERT INTO billing_orders (order_no, tenant_id, tier, months, list_price_cents, pay_cents, status, created_at, expires_at, paid_at) \
             VALUES (?, ?, 'plus', 1, 1000, 1000, 'paid', ?, 0, ?)",
        )
        .bind(no)
        .bind(tenant)
        .bind(paid_at)
        .bind(paid_at)
        .execute(pool)
        .await
        .unwrap();
    }
    async fn add_sub(pool: &SqlitePool, tenant: i64, tier: &str, starts_at: i64, ends_at: i64) {
        sqlx::query(
            "INSERT INTO subscriptions (tenant_id, tier, status, source, source_ref, starts_at, ends_at, created_at) \
             VALUES (?, ?, 'active', 'purchase', ?, ?, ?, ?)",
        )
        .bind(tenant)
        .bind(tier)
        .bind(format!("ord-{tenant}-{ends_at}"))
        .bind(starts_at)
        .bind(ends_at)
        .bind(starts_at)
        .execute(pool)
        .await
        .unwrap();
    }

    // 免费普通账号（窗口起点已存在、当时无有效订阅）
    let t_free_old = add_tenant(&t.pool, "free-old@example.com", "free", from - 100, false).await;
    let _ = t_free_old;
    let t_convert = add_tenant(&t.pool, "convert@example.com", "free", from - 100, false).await;
    let t_old_payer = add_tenant(&t.pool, "old-payer@example.com", "free", from - 100, false).await;
    add_order(&t.pool, "OLD-1", t_old_payer, from - 200).await;
    // 窗口内注册的新账号：不计入转化分母/分子
    let t_new = add_tenant(&t.pool, "new@example.com", "free", now - 1000, false).await;
    add_order(&t.pool, "NEW-1", t_new, now - 500).await;
    // 窗口内首次付费：转化分子
    add_order(&t.pool, "CONV-1", t_convert, now - 400).await;
    // 管理员永远不计入
    let t_admin = add_tenant(&t.pool, "admin-stats@example.com", "free", from - 100, true).await;
    add_order(&t.pool, "ADM-1", t_admin, now - 300).await;
    add_sub(&t.pool, t_admin, "plus", from - 86_400, now - 100).await;

    // 到期未续费（流失）
    let t_churn = add_tenant(&t.pool, "churn@example.com", "free", from - 100, false).await;
    add_sub(&t.pool, t_churn, "plus", from - 86_400, now - 2000).await;
    // 到期后再次付费（续费）
    let t_renew = add_tenant(&t.pool, "renew@example.com", "free", from - 100, false).await;
    add_sub(&t.pool, t_renew, "plus", from - 86_400, now - 3000).await;
    add_order(&t.pool, "RENEW-1", t_renew, now - 1000).await;

    // 当前有效付费租户（用于套餐使用率）：Plus 上限 15 个云端任务，用 2 个
    let t_active = add_tenant(
        &t.pool,
        "active-paid@example.com",
        "plus",
        from - 100,
        false,
    )
    .await;
    add_sub(&t.pool, t_active, "plus", from - 86_400, now + 20 * 86_400).await;
    for i in 0..2 {
        sqlx::query(
            "INSERT INTO tasks (tenant_id, local_id, kind, name, schedule_json, executor, enabled, created_at, updated_at) \
             VALUES (?, ?, 'zepp-step', ?, '{}', 'cloud', 1, 0, 0)",
        )
        .bind(t_active)
        .bind(format!("task-{i}"))
        .bind(format!("任务{i}"))
        .execute(&t.pool)
        .await
        .unwrap();
    }

    // 运行记录：今天 1 条（站点 demo）、3 天前 1 条
    sqlx::query(
        "INSERT INTO runs (id, tenant_id, task_local_id, site, business_day, outcome, trigger, created_at) \
         VALUES ('r-today', ?, 'task-0', 'demo', 'd1', 'checked-in', 'manual', ?)",
    )
    .bind(t_active)
    .bind(now)
    .execute(&t.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO runs (id, tenant_id, task_local_id, site, business_day, outcome, trigger, created_at) \
         VALUES ('r-old', ?, 'task-0', 'demo', 'd0', 'checked-in', 'manual', ?)",
    )
    .bind(t_active)
    .bind(now - 3 * 86_400)
    .execute(&t.pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO site_limits (site, daily_cap) VALUES ('demo', 10)")
        .execute(&t.pool)
        .await
        .unwrap();

    // 云端作业：1 条逾期队列 + 1 条已结束且重试过（100 秒延迟）
    sqlx::query(
        "INSERT INTO cloud_jobs (id, tenant_id, task_local_id, kind, business_day, status, run_at, updated_at) \
         VALUES ('j-queued', ?, 'task-0', 'zepp-step', 'd2', 'queued', ?, ?)",
    )
    .bind(t_active)
    .bind(now - 60)
    .bind(now - 60)
    .execute(&t.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO cloud_jobs (id, tenant_id, task_local_id, kind, business_day, status, attempts, run_at, updated_at) \
         VALUES ('j-done', ?, 'task-0', 'zepp-step', 'd1', 'done', 2, ?, ?)",
    )
    .bind(t_active)
    .bind(now - 3600)
    .bind(now - 3500)
    .execute(&t.pool)
    .await
    .unwrap();

    let stats = timerbox_cloud::membership_report::business_stats(&t.pool, now)
        .await
        .unwrap();
    assert_eq!(
        stats.conversion.free_base, 3,
        "窗口初免费普通用户：free-old/convert/old-payer"
    );
    assert_eq!(
        stats.conversion.paid_users, 1,
        "只有窗口内首次付费且窗口初已存在才计数"
    );
    assert_eq!(stats.conversion.rate_pct, Some(33.33));

    assert_eq!(
        stats.renewal.expired_users, 2,
        "churn 与 renew 各到期一次；管理员不计"
    );
    assert_eq!(stats.renewal.renewed_users, 1);
    assert_eq!(stats.renewal.churned_users, 1);
    assert_eq!(stats.renewal.rate_pct, Some(50.0));
    let trend_total: (i64, i64) = stats
        .renewal
        .trend
        .iter()
        .fold((0, 0), |(e, r), d| (e + d.expired, r + d.renewed));
    assert_eq!(trend_total, (2, 1));

    let cap = &stats.capacity;
    assert_eq!(cap.runs_today, 1);
    assert_eq!(cap.runs_7d, 2);
    assert_eq!(cap.queued_jobs, 1);
    assert_eq!(cap.due_jobs, 1);
    assert!(cap.oldest_due_seconds >= 60, "{}", cap.oldest_due_seconds);
    assert_eq!(cap.job_latency_avg_secs, Some(100.0));
    assert_eq!(cap.job_latency_max_secs, Some(100));
    assert_eq!(cap.finished_jobs_7d, 1);
    assert_eq!(cap.retry_jobs_7d, 1);
    assert_eq!(cap.retry_rate_pct, Some(100.0));
    assert_eq!(cap.paid_tenants_with_limit, 1);
    // Plus 15 个任务上限，用 2 个 → 13.33%
    assert_eq!(cap.plan_utilization_pct, Some(13.33));
    assert_eq!(cap.busiest_site.as_deref(), Some("demo"));
    assert_eq!(cap.site_saturation_pct, Some(10.0));
    assert_eq!(cap.storage_cost, "未采集");
    assert_eq!(cap.compute_cost, "未采集");

    // JSON 序列化后字段名与口径注释一致（数组形状供管理端展示）
    let v = serde_json::to_value(&stats).unwrap();
    assert_eq!(v["conversion"]["rate_pct"], 33.33);
    assert_eq!(v["renewal"]["expired_users"], 2);
    assert_eq!(v["capacity"]["retry_rate_pct"], 100.0);
    assert_eq!(v["capacity"]["storage_cost"], "未采集");
    assert!(v["capacity"]["uncollected"].as_array().unwrap().len() >= 2);
}

#[tokio::test]
async fn shadow_mode_records_diffs_without_changing_actual_limits() {
    let t = setup().await;
    settings::set(&t.pool, membership::ENABLED, "0")
        .await
        .unwrap();
    let admin = setup_admin(&t, "shadow-admin@example.com").await;
    let (id, token) = setup_tenant(&t, "shadow@example.com").await;
    let tenant = TenantId(id);

    // 开关关闭：实际额度仍是旧口径（Free 10 任务 / 5 凭据）
    let lim = timerbox_cloud::quota::for_tenant(&t.pool, tenant)
        .await
        .unwrap();
    assert_eq!(lim.tasks, 10);
    assert_eq!(lim.credentials, 5);

    let diffs: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT scope, old_limit, new_limit FROM membership_shadow_diffs WHERE tenant_id = ? ORDER BY scope",
    )
    .bind(id)
    .fetch_all(&t.pool)
    .await
    .unwrap();
    assert_eq!(
        diffs,
        vec![
            // 开关关闭时 AI 额度沿用全局默认（记 0），打开后 Free 收紧为 30 次/日
            ("ai_daily_limit".to_string(), 0, 30),
            ("cloud_accounts".to_string(), 5, 3),
            ("cloud_tasks".to_string(), 10, 1)
        ]
    );
    // 差异表只含配额项与数字，不含凭据内容
    let cols: Vec<(String,)> =
        sqlx::query_as("SELECT name FROM pragma_table_info('membership_shadow_diffs')")
            .fetch_all(&t.pool)
            .await
            .unwrap();
    let names: Vec<String> = cols.into_iter().map(|(n,)| n).collect();
    assert_eq!(
        names,
        vec![
            "day",
            "scope",
            "tenant_id",
            "old_limit",
            "new_limit",
            "seen_at"
        ]
    );

    // 同一天重复检查不重复写行
    timerbox_cloud::quota::for_tenant(&t.pool, tenant)
        .await
        .unwrap();
    // 差异项是 cloud_tasks / cloud_accounts / ai_daily_limit 三项
    let (count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM membership_shadow_diffs WHERE tenant_id = ?")
            .bind(id)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(count, 3);

    // 只读汇总接口：普通用户 403，管理员可看到受影响租户与收紧项
    let res = send(
        &t.app,
        api(
            "GET",
            "/api/app/admin/membership/shadow-diffs",
            &token,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let res = send(
        &t.app,
        api(
            "GET",
            "/api/app/admin/membership/shadow-diffs?days=7",
            &admin,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_json(res).await;
    assert_eq!(body["enabled"], false);
    assert_eq!(body["summary"]["tenants"], 1);
    assert_eq!(body["summary"]["tighten_tenants"], 1);
    let list = body["diffs"].as_array().unwrap();
    let tasks = list.iter().find(|d| d["scope"] == "cloud_tasks").unwrap();
    assert_eq!(tasks["old_limit"], 10);
    assert_eq!(tasks["new_limit"], 1);
    assert_eq!(tasks["tenants"], 1);
    assert_eq!(tasks["tightened"], 1);

    // 打开开关后：实际额度改为新口径，且不再写观察差异
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    let lim = timerbox_cloud::quota::for_tenant(&t.pool, tenant)
        .await
        .unwrap();
    assert_eq!(lim.tasks, 1);
    assert_eq!(lim.credentials, 3);
    let (count,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM membership_shadow_diffs WHERE tenant_id = ?")
            .bind(id)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(count, 3);
    let res = send(
        &t.app,
        api(
            "GET",
            "/api/app/admin/membership/shadow-diffs?days=7",
            &admin,
            None,
        ),
    )
    .await;
    assert_eq!(body_json(res).await["enabled"], true);
}

#[tokio::test]
async fn trial_admin_preview_is_scoped_and_enabling_keeps_existing_grants() {
    let t = setup().await;
    let (_, token) = setup_tenant(&t, "trialuser@example.com").await;
    let admin = setup_admin(&t, "trialadmin@example.com").await;
    let path = "/api/app/admin/membership/trial";
    let policy = serde_json::to_value(timerbox_cloud::trial::Policy::default()).unwrap();
    for method in ["GET", "POST"] {
        let res = send(
            &t.app,
            api(
                method,
                path,
                &token,
                (method == "POST").then(|| policy.clone()),
            ),
        )
        .await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN);
    }
    let preview = body_json(send(&t.app, api("GET", path, &admin, None)).await).await;
    assert_eq!(preview["enabled"], false);
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    let now = chrono::Utc::now().timestamp();
    let (id, member) = setup_tenant(&t, "member@example.com").await;
    seed_subscription(&t.pool, id, "starter", now + 86400, now).await;
    let saved = body_json(send(&t.app, api("POST", path, &admin, Some(policy))).await).await;
    assert_eq!(saved["enabled"], true);
    let status =
        body_json(send(&t.app, api("GET", "/api/app/membership", &member, None)).await).await;
    assert_eq!(status["tier"], "starter");
    assert_eq!(status["trial"]["state"], "paid");
    assert_eq!(status["entitlements"]["cloud_tasks"], 5);
    let off = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/membership/settings",
            &admin,
            Some(json!({"enabled":false})),
        ),
    )
    .await;
    assert_eq!(off.status(), StatusCode::BAD_REQUEST);
}
