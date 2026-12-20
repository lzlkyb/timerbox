//! 方案 §9.3 / §11 第三阶段：累计成果、注册赠礼展示、会员有效期变化明细与 /api/meta 会员开关。

mod common;

use common::*;
use serde_json::json;
use timerbox_cloud::membership::{self, Tier};
use timerbox_cloud::membership_ops as ops;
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

async fn insert_run(t: &T, tenant: i64, id: &str, outcome: &str, created_at: i64) {
    sqlx::query(
        "INSERT INTO runs (id, tenant_id, task_local_id, business_day, outcome, trigger, created_at) \
         VALUES (?, ?, 'cloud-task', '2026-12-20', ?, 'schedule', ?)",
    )
    .bind(id)
    .bind(tenant)
    .bind(outcome)
    .bind(created_at)
    .execute(&t.pool)
    .await
    .unwrap();
}

async fn register_account(t: &T, email: &str, code: &str) -> Value {
    let now = chrono::Utc::now().timestamp();
    sqlx::query(
        "INSERT INTO email_codes (email, code_hash, expires_at, created_at, attempts) \
         VALUES (?, ?, ?, ?, 0) \
         ON CONFLICT(email) DO UPDATE SET code_hash = excluded.code_hash, expires_at = excluded.expires_at, \
           created_at = excluded.created_at, attempts = 0",
    )
    .bind(email)
    .bind(auth::token_hash(code))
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
                    "email": email,
                    "code": code,
                    "password": "password-123",
                    "terms": true,
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK, "注册失败 {email}");
    body_json(res).await
}

#[tokio::test]
async fn achievements_counts_real_runs_tasks_and_streak_with_tenant_isolation() {
    let t = setup().await;
    let now = chrono::Utc::now().timestamp();
    let tenant = auth::create_tenant(&t.pool, "ach@mail.test", "password-123", false)
        .await
        .unwrap();
    let token = app_login(&t.app, "ach@mail.test", "password-123").await;
    // 另一个租户的数据不能算进来
    let other = auth::create_tenant(&t.pool, "other@mail.test", "password-123", false)
        .await
        .unwrap();
    insert_run(&t, other.0, "o1", "success", now - 60).await;

    // 尚未有托管任务：托管任务数 0、连续天数 0（没有成功记录）
    let res = send(&t.app, api("GET", "/api/app/membership", &token, None)).await;
    assert_eq!(res.status(), StatusCode::OK);
    let s = body_json(res).await;
    assert_eq!(s["achievements"]["today_done"], 0);
    assert_eq!(s["achievements"]["total_success"], 0);
    assert_eq!(s["achievements"]["hosted_tasks"], 0);
    assert_eq!(s["achievements"]["streak_days"], 0);
    assert_eq!(s["achievements"]["timezone"], "Asia/Shanghai");
    assert!(s["register_gift"].is_null(), "没有注册赠礼时为 null");

    // 一条云端任务 + 一条本地任务（本地任务不计入托管任务数）
    sqlx::query(
        "INSERT INTO tasks (tenant_id, local_id, kind, name, schedule_json, executor, enabled, created_at, updated_at) \
         VALUES (?, 'cloud-task', 'zepp-step', '云端刷步', '{}', 'cloud', 1, ?, ?)",
    )
    .bind(tenant.0)
    .bind(now)
    .bind(now)
    .execute(&t.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO tasks (tenant_id, local_id, kind, name, schedule_json, executor, enabled, created_at, updated_at) \
         VALUES (?, 'local-task', 'zepp-step', '本地刷步', '{}', 'local', 1, ?, ?)",
    )
    .bind(tenant.0)
    .bind(now)
    .bind(now)
    .execute(&t.pool)
    .await
    .unwrap();

    let d = 86_400;
    // 用统一计量时区的当地自然日定位昨天/前天，避免测试跨零点时落在相邻日
    let today_start = timerbox_cloud::quota::day_window("Asia/Shanghai", now).0;
    let (t1, t2) = if now > today_start + 2 {
        (today_start + 1, today_start + 2)
    } else {
        (now, now)
    };
    let noon_back = |days: i64| today_start - days * d + 12 * 3600;
    // 今天成功 2 条（checked-in / success，同日只算一个自然日）、昨天 1 条（success）、
    // 前天 1 条（already-checked-in）；3 天前是失败（不计入成功，也打断连续）；
    // 4 天前有一条成功但不与最近连续段相连
    insert_run(&t, tenant.0, "r1", "checked-in", t1).await;
    insert_run(&t, tenant.0, "r6", "success", t2).await;
    insert_run(&t, tenant.0, "r2", "success", noon_back(1)).await;
    insert_run(&t, tenant.0, "r3", "already-checked-in", noon_back(2)).await;
    insert_run(&t, tenant.0, "r4", "failed", noon_back(3)).await;
    insert_run(&t, tenant.0, "r5", "checked", noon_back(4)).await;

    let res = send(&t.app, api("GET", "/api/app/membership", &token, None)).await;
    let s = body_json(res).await;
    assert_eq!(s["achievements"]["today_done"], 2, "今天 2 条成功");
    assert_eq!(
        s["achievements"]["total_success"], 5,
        "成功记录 5 条，失败不计"
    );
    assert_eq!(
        s["achievements"]["hosted_tasks"], 1,
        "只算 executor=cloud 的任务"
    );
    assert_eq!(
        s["achievements"]["streak_days"], 3,
        "今天、昨天、前天连续 3 天"
    );
    assert_eq!(s["achievements"]["timezone"], "Asia/Shanghai");

    // 会员开关未打开（灰度前）
    assert_eq!(s["membership_enabled"], false);

    // 今天还没成功记录：从昨天起数，仍然连续（不因今天未跑而断）
    sqlx::query("DELETE FROM runs WHERE tenant_id = ? AND created_at >= ?")
        .bind(tenant.0)
        .bind(today_start)
        .execute(&t.pool)
        .await
        .unwrap();
    let res = send(&t.app, api("GET", "/api/app/membership", &token, None)).await;
    let s = body_json(res).await;
    assert_eq!(s["achievements"]["today_done"], 0);
    assert_eq!(
        s["achievements"]["streak_days"], 2,
        "今天无记录从昨天起数 2 天"
    );
}

#[tokio::test]
async fn register_gift_and_membership_history_are_shown_to_the_user() {
    let t = setup().await;
    settings::set(&t.pool, settings::REGISTRATION, "open")
        .await
        .unwrap();

    // 会员开关关闭：可以注册，但没有注册赠礼
    assert_eq!(meta(&t.app).await["membership_enabled"], false);
    let off = register_account(&t, "off@mail.test", "111222").await;
    assert!(off["register_gift"].is_null(), "开关关闭时不赠送");
    let off_token = off["token"].as_str().unwrap().to_string();
    let res = send(&t.app, api("GET", "/api/app/membership", &off_token, None)).await;
    assert!(body_json(res).await["register_gift"].is_null());

    // 打开会员开关：/api/meta 反映开关状态；新注册用户获赠 1 个月 Starter，注册响应直接带回
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    assert_eq!(meta(&t.app).await["membership_enabled"], true);
    let res = register_account(&t, "gift@mail.test", "333444").await;
    let gift = &res["register_gift"];
    assert_eq!(gift["granted"], true);
    assert_eq!(gift["tier"], "starter");
    assert_eq!(gift["tier_name"], "Starter");
    assert_eq!(gift["tier_subtitle"], "轻享版");
    assert_eq!(gift["months"], 1);
    assert_eq!(gift["active"], true);
    let end_at = gift["end_at"].as_i64().unwrap();
    assert!(end_at > chrono::Utc::now().timestamp() + 20 * 86_400);
    let gift_token = res["token"].as_str().unwrap().to_string();

    // 会员状态：注册赠礼来源与到期时间一并给出
    let res = send(&t.app, api("GET", "/api/app/membership", &gift_token, None)).await;
    let s = body_json(res).await;
    assert_eq!(s["tier"], "starter");
    assert_eq!(s["subscription_tier"], "starter");
    assert_eq!(s["subscription_source"], "grant");
    assert!(
        s["subscription_source_ref"]
            .as_str()
            .unwrap()
            .starts_with("register_gift_2026:"),
        "{}",
        s["subscription_source_ref"]
    );
    assert_eq!(s["current_period_end"], end_at);
    assert_eq!(s["register_gift"]["granted"], true);
    assert_eq!(s["register_gift"]["end_at"], end_at);
    assert_eq!(s["register_gift"]["active"], true);
    // 累计成果字段一并返回（新用户尚无任务与运行）
    assert_eq!(s["achievements"]["hosted_tasks"], 0);
    assert_eq!(s["achievements"]["streak_days"], 0);

    // 有效期变化明细：注册赠送一条
    let res = send(
        &t.app,
        api("GET", "/api/app/membership/history", &gift_token, None),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let hist = body_json(res).await;
    let items = hist["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["kind"], "grant");
    assert_eq!(items[0]["label"], "新用户注册赠送");
    assert_eq!(items[0]["tier"], "starter");
    assert_eq!(items[0]["tier_name"], "Starter");
    assert_eq!(items[0]["days"], 30);
    assert_eq!(items[0]["new_end_at"], end_at);
    assert!(items[0]["created_at"].as_i64().unwrap() > 0);

    // 批量补偿（同走 membership_events）在明细里显示为「故障补偿」，并且不泄露内部原因
    let tenant = auth::create_tenant(&t.pool, "comp@mail.test", "password-123", false)
        .await
        .unwrap();
    let (ok, skipped) = ops::grant_batch(
        &t.pool,
        ops::GrantBatch {
            operator: "admin@mail.test",
            batch_key: "incident:9:global:1",
            tier: Tier::Plus,
            months: 0,
            days: 3,
            tenant_ids: &[tenant.0],
            reason: "内部原因不应展示",
        },
    )
    .await
    .unwrap();
    assert_eq!((ok, skipped), (1, 0));
    let token = app_login(&t.app, "comp@mail.test", "password-123").await;
    let res = send(&t.app, api("GET", "/api/app/membership", &token, None)).await;
    let s = body_json(res).await;
    assert_eq!(s["tier"], "plus");
    assert!(s["register_gift"].is_null(), "补偿不是注册赠礼");
    let res = send(
        &t.app,
        api("GET", "/api/app/membership/history", &token, None),
    )
    .await;
    let hist_text = body_text(res).await;
    assert!(hist_text.contains("故障补偿"), "{hist_text}");
    assert!(hist_text.contains("\"days\":3"), "{hist_text}");
    assert!(
        !hist_text.contains("内部原因不应展示"),
        "明细不能回传内部原因"
    );

    // 历史明细按租户隔离：另一个账号看不到别人的记录，也要求登录
    let res = send(
        &t.app,
        api("GET", "/api/app/membership/history", &off_token, None),
    )
    .await;
    assert!(body_json(res).await["items"].as_array().unwrap().is_empty());
    let res = send(
        &t.app,
        Request::builder()
            .uri("/api/app/membership/history")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}
