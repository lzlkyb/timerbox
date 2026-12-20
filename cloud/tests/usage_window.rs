//! 方案 §4.2：统一租户计量时区、每日执行额度预留/释放、排队作业开始前重核资格，
//! 以及方案 §3.3 订单锁定价格版本。

mod common;

use common::*;
use serde_json::json;
use timerbox_cloud::billing;
use timerbox_cloud::membership::{self, Tier};
use timerbox_cloud::settings;
use timerbox_cloud::usage;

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
async fn usage_window_is_unified_and_survives_timezone_change() {
    let t = setup().await;
    let token = app_login(&t.app, "a@example.com", "password-123").await;
    let dev = cloud_device(&t, "zepp-step", None).await;
    // 任务自身调度时区改成纽约：排期仍按任务时区，额度仍按租户统一计量时区（默认上海）
    sqlx::query("UPDATE tasks SET timezone = 'America/New_York' WHERE tenant_id = ?")
        .bind(t.tenant.0)
        .execute(&t.pool)
        .await
        .unwrap();
    let now = chrono::Utc::now().timestamp();
    let status = executor::trigger(&t.pool, t.tenant, dev.device_id, "zepp-step-1")
        .await
        .unwrap();
    assert!(matches!(status, executor::Trigger::Queued));

    // 预留行与作业在同一事务里写入，计量窗口按统一时区（上海）切分
    let (start, end): (i64, i64) = sqlx::query_as(
        "SELECT day_start, day_end FROM cloud_usage_reservations WHERE tenant_id = ?",
    )
    .bind(t.tenant.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let (sh_start, sh_end) = timerbox_cloud::quota::day_window("Asia/Shanghai", now);
    assert_eq!((start, end), (sh_start, sh_end));

    // 重复点击不会新建作业也不会多占额度
    let again = executor::trigger(&t.pool, t.tenant, dev.device_id, "zepp-step-1")
        .await
        .unwrap();
    assert!(matches!(again, executor::Trigger::AlreadyQueued));
    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM cloud_usage_reservations WHERE tenant_id = ?")
            .bind(t.tenant.0)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(count, 1);
    assert_eq!(usage::used(&t.pool, t.tenant, now).await.unwrap(), 1);

    // 接口返回 reset_at 与计量时区
    let res = send(&t.app, api("GET", "/api/app/membership", &token, None)).await;
    let st = body_json(res).await;
    assert_eq!(st["usage"]["daily_cloud_runs"]["used"], 1);
    assert_eq!(st["usage"]["daily_cloud_runs"]["timezone"], "Asia/Shanghai");
    assert_eq!(st["usage"]["daily_cloud_runs"]["reset_at"], sh_end);

    // 管理员改计量时区：无效时区被拒；改成纽约后当前窗口已用额度不变
    let admin = auth::create_tenant(&t.pool, "adm@example.com", "password-123", true)
        .await
        .unwrap();
    let _ = admin;
    let admin_token = app_login(&t.app, "adm@example.com", "password-123").await;
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/membership/usage-timezone",
            &admin_token,
            Some(json!({"timezone": "Beijing"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/membership/usage-timezone",
            &admin_token,
            Some(json!({"timezone": "America/New_York"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(usage::timezone(&t.pool).await.unwrap(), "America/New_York");

    let res = send(&t.app, api("GET", "/api/app/membership", &token, None)).await;
    let st = body_json(res).await;
    assert_eq!(
        st["usage"]["daily_cloud_runs"]["used"], 1,
        "改时区不重置已用额度"
    );
    assert_eq!(st["usage"]["daily_cloud_runs"]["timezone"], "Asia/Shanghai");
    assert_eq!(st["usage"]["daily_cloud_runs"]["reset_at"], sh_end);

    // 下一个窗口才按新时区切分
    let next = usage::window(&t.pool, sh_end + 10).await.unwrap();
    let (ny_start, ny_end) = timerbox_cloud::quota::day_window("America/New_York", sh_end + 10);
    assert_eq!(next.timezone, "America/New_York");
    assert_eq!((next.start, next.end), (ny_start, ny_end));
}

#[tokio::test]
async fn reservation_is_unique_and_release_is_idempotent() {
    let t = setup().await;
    let now = chrono::Utc::now().timestamp();
    let win = usage::window(&t.pool, now).await.unwrap();
    // 先放一条作业行（外键无，但统计要 join 得到）
    sqlx::query(
        "INSERT INTO cloud_jobs (id, tenant_id, device_id, task_local_id, kind, business_day, \
         status, run_at, trigger, updated_at, created_at) \
         VALUES ('j1', ?, NULL, 't', 'zepp-step', '2026-12-15', 'queued', ?, 'schedule', ?, ?)",
    )
    .bind(t.tenant.0)
    .bind(now)
    .bind(now)
    .bind(now)
    .execute(&t.pool)
    .await
    .unwrap();
    let mut conn = t.pool.acquire().await.unwrap();
    assert!(
        usage::reserve(&mut conn, t.tenant, "j1", &win, now)
            .await
            .unwrap()
    );
    // 同一作业重复预留被唯一约束挡住，不重复占用
    assert!(
        !usage::reserve(&mut conn, t.tenant, "j1", &win, now)
            .await
            .unwrap()
    );
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cloud_usage_reservations")
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    assert_eq!(n, 1);
    assert_eq!(usage::used_in(&mut conn, t.tenant, &win).await.unwrap(), 1);

    // 释放幂等：第一次写入释放时间，第二次不覆盖；释放后不再计入额度
    assert!(
        usage::release(&mut conn, t.tenant, "j1", now)
            .await
            .unwrap()
    );
    assert!(
        usage::release(&mut conn, t.tenant, "j1", now + 30)
            .await
            .unwrap()
    );
    let released: Option<i64> =
        sqlx::query_scalar("SELECT released_at FROM cloud_usage_reservations WHERE job_id = 'j1'")
            .fetch_one(&mut *conn)
            .await
            .unwrap();
    assert_eq!(released, Some(now));
    assert_eq!(usage::used_in(&mut conn, t.tenant, &win).await.unwrap(), 0);
}

#[tokio::test]
async fn queued_jobs_beyond_limit_are_stopped_and_released_before_start() {
    let t = setup().await;
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    let now = chrono::Utc::now().timestamp();
    let win = usage::window(&t.pool, now).await.unwrap();
    // Free 每日 30 次：29 个已完成作业占用名额，再排 3 个排队作业 → 只保留最早的 1 个
    for i in 0..29 {
        sqlx::query(
            "INSERT INTO cloud_jobs (id, tenant_id, device_id, task_local_id, kind, business_day, \
             status, run_at, trigger, updated_at, created_at) \
             VALUES (?, ?, NULL, 't', 'zepp-step', '2026-12-15', 'done', ?, 'schedule', ?, ?)",
        )
        .bind(format!("done-{i}"))
        .bind(t.tenant.0)
        .bind(now - 100)
        .bind(now - 100)
        .bind(now - 100)
        .execute(&t.pool)
        .await
        .unwrap();
    }
    for i in 0..3 {
        let id = format!("q-{i}");
        sqlx::query(
            "INSERT INTO cloud_jobs (id, tenant_id, device_id, task_local_id, kind, business_day, \
             status, run_at, trigger, updated_at, created_at) \
             VALUES (?, ?, NULL, 't', 'zepp-step', '2026-12-15', 'queued', ?, 'schedule', ?, ?)",
        )
        .bind(&id)
        .bind(t.tenant.0)
        .bind(now + i)
        .bind(now + i)
        .bind(now + i)
        .execute(&t.pool)
        .await
        .unwrap();
        let mut conn = t.pool.acquire().await.unwrap();
        usage::reserve(&mut conn, t.tenant, &id, &win, now)
            .await
            .unwrap();
    }
    assert_eq!(usage::used(&t.pool, t.tenant, now).await.unwrap(), 32);

    let trimmed = usage::trim_queue(&t.pool, now).await.unwrap();
    assert_eq!(trimmed, 2, "已开始的 29 个不动，排队只留 1 个（30 上限）");
    let kept: Vec<(String, String)> =
        sqlx::query_as("SELECT id, status FROM cloud_jobs WHERE id LIKE 'q-%' ORDER BY id")
            .fetch_all(&t.pool)
            .await
            .unwrap();
    assert_eq!(
        kept,
        vec![
            ("q-0".into(), "queued".into()),
            ("q-1".into(), "failed".into()),
            ("q-2".into(), "failed".into()),
        ]
    );
    let detail: String = sqlx::query_scalar("SELECT detail FROM cloud_jobs WHERE id = 'q-1'")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert!(detail.contains("额度"), "{detail}");
    // 释放后不再计入额度：29 个已完成 + 1 个排队 = 30
    assert_eq!(usage::used(&t.pool, t.tenant, now).await.unwrap(), 30);
    let released: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM cloud_usage_reservations WHERE released_at IS NOT NULL",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(released, 2);
    // 再跑一轮没有可收的了
    assert_eq!(usage::trim_queue(&t.pool, now).await.unwrap(), 0);

    // 升级到 Starter（80 次/日）后额度充足：剩下的排队作业不再被收，已被收掉的不会复活
    timerbox_cloud::membership_ops::grant_batch(
        &t.pool,
        timerbox_cloud::membership_ops::GrantBatch {
            operator: "adm@example.com",
            batch_key: "usage-trim-upgrade",
            tier: Tier::Starter,
            months: 1,
            days: 0,
            tenant_ids: &[t.tenant.0],
            reason: "额度测试",
        },
    )
    .await
    .unwrap();
    assert_eq!(usage::trim_queue(&t.pool, now).await.unwrap(), 0);
    let statuses: Vec<(String, String)> =
        sqlx::query_as("SELECT id, status FROM cloud_jobs WHERE id LIKE 'q-%' ORDER BY id")
            .fetch_all(&t.pool)
            .await
            .unwrap();
    assert_eq!(
        statuses,
        vec![
            ("q-0".into(), "queued".into()),
            ("q-1".into(), "failed".into()),
            ("q-2".into(), "failed".into()),
        ]
    );
}

#[tokio::test]
async fn orders_lock_price_version() {
    let t = setup().await;
    let token = app_login(&t.app, "a@example.com", "password-123").await;
    let now = chrono::Utc::now().timestamp();
    let order = billing::create_order(&t.pool, t.tenant, Tier::Plus, 1, "pv-1", now)
        .await
        .unwrap();
    assert_eq!(order.price_version, billing::PRICE_VERSION);
    assert_eq!(order.price_version, "v1");
    let stored: String =
        sqlx::query_scalar("SELECT price_version FROM billing_orders WHERE order_no = ?")
            .bind(&order.order_no)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(stored, "v1");
    let res = send(
        &t.app,
        api(
            "GET",
            &format!("/api/app/billing/orders/{}", order.order_no),
            &token,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["price_version"], "v1");
    // 幂等键复用同一订单，价格版本保留
    let again = billing::create_order(&t.pool, t.tenant, Tier::Plus, 1, "pv-1", now)
        .await
        .unwrap();
    assert_eq!(again.order_no, order.order_no);
    assert_eq!(again.price_version, "v1");
}
