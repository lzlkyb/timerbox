//! 方案 §3.12：系统故障补偿——故障事件、受影响用户候选名单预览、补偿批次创建与发放、
//! 幂等与失败重试、通知与已读统计、结果导出、单用户手工补偿、管理端路由权限。

mod common;

use common::*;
use timerbox_cloud::billing;
use timerbox_cloud::membership::{self, Tier};
use timerbox_cloud::models::TenantId;
use timerbox_cloud::service_incidents as inc;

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

async fn member(t: &T, email: &str, admin: bool) -> TenantId {
    auth::create_tenant(&t.pool, email, "password-123", admin)
        .await
        .unwrap()
}

async fn tenant_id_of(t: &T, email: &str) -> i64 {
    sqlx::query_scalar("SELECT id FROM tenants WHERE email = ?")
        .bind(email)
        .fetch_one(&t.pool)
        .await
        .unwrap()
}

/// 给租户发一段有效订阅（用于准备「受影响时是付费用户」的场景）。
async fn give_sub(
    t: &T,
    tenant: TenantId,
    tier: Tier,
    days: i64,
    source: &str,
    source_ref: &str,
    now: i64,
) -> (i64, i64) {
    let mut conn = t.pool.acquire().await.unwrap();
    billing::grant_subscription(
        &mut conn,
        billing::GrantSpec {
            tenant_id: tenant.0,
            tier,
            source,
            source_ref,
            base: 0,
            days,
            months: 0,
            now,
        },
    )
    .await
    .unwrap()
}

async fn app_login(app: &Router, email: &str, password: &str) -> String {
    let res = send(
        app,
        post_json(
            "/api/app/login",
            json!({"email": email, "password": password}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_json(res).await;
    body["token"].as_str().unwrap().to_string()
}

fn auth_get(uri: String, token: &str) -> Request<Body> {
    Request::builder()
        .method("GET")
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap()
}

fn auth_post(uri: String, token: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

/// 造一条失败作业（`cloud_jobs` 需要 tasks 行做外键？没有外键，直接插）。
async fn failed_job(t: &T, tenant: i64, id: &str, at: i64) {
    sqlx::query(
        "INSERT INTO cloud_jobs (id, tenant_id, task_local_id, kind, business_day, status, attempts, run_at, trigger, detail, updated_at) \
         VALUES (?, ?, 't1', 'zepp-checkin', '2026-12-20', 'failed', 3, ?, 'schedule', '上游错误', ?)",
    )
    .bind(id)
    .bind(tenant)
    .bind(at)
    .bind(at)
    .execute(&t.pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn incident_candidates_batch_run_notify_stats_export_and_retry() {
    let t = setup().await;
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    let now = chrono::Utc::now().timestamp();
    let admin = member(&t, "admin@corp.example", true).await;
    let paid = member(&t, "paid@corp.example", false).await;
    let free = member(&t, "free@corp.example", false).await;
    let frozen = member(&t, "frozen@corp.example", false).await;
    let _test = member(&t, "t@test.local", false).await; // 测试邮箱不参与自动名单
    sqlx::query("UPDATE tenants SET status = 'disabled' WHERE id = ?")
        .bind(frozen.0)
        .execute(&t.pool)
        .await
        .unwrap();
    // paid 是 Max 有效会员（受影响时档位 Max），free 是普通免费用户
    give_sub(&t, paid, Tier::Max, 10, "purchase", "ord-max", now - 3600).await;
    // 故障窗口内：paid 有两次失败作业 + 一条失败运行；free 只有设备活动
    failed_job(&t, paid.0, "j1", now - 1800).await;
    failed_job(&t, paid.0, "j2", now - 1200).await;
    sqlx::query(
        "INSERT INTO runs (id, tenant_id, task_local_id, site, account, business_day, outcome, detail, trigger, elapsed_ms, created_at) \
         VALUES ('r1', ?, 't1', 'zepp', 'a', '2026-12-20', 'failed', '上游错误', 'schedule', 100, ?)",
    )
    .bind(paid.0)
    .bind(now - 1500)
    .execute(&t.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO devices (id, tenant_id, name, token_hash, created_at, last_seen_at) \
         VALUES (1, ?, '设备', 'h1', ?, ?)",
    )
    .bind(free.0)
    .bind(now - 10 * 86_400)
    .bind(now - 600)
    .execute(&t.pool)
    .await
    .unwrap();

    // 1. 创建故障事件
    let started = now - 3600;
    let event_id = inc::create_incident(
        &t.pool,
        "admin@corp.example",
        "Step 同步服务中断",
        "regional",
        started,
        0,
        "",
        "",
        "值班",
        "Step 同步服务在 12 月 20 日出现中断。",
        "上游证书过期",
        now,
    )
    .await
    .unwrap();
    // 校验边界：未知范围 / 空标题 / 开始时间晚于当前
    assert!(
        inc::create_incident(
            &t.pool, "a", "", "regional", started, 0, "", "", "", "", "", now
        )
        .await
        .is_err()
    );
    assert!(
        inc::create_incident(
            &t.pool, "a", "x", "huge", started, 0, "", "", "", "", "", now
        )
        .await
        .is_err()
    );
    assert!(
        inc::create_incident(
            &t.pool,
            "a",
            "x",
            "regional",
            now + 3600,
            0,
            "",
            "",
            "",
            "",
            "",
            now
        )
        .await
        .is_err()
    );

    // 2. 候选名单预览：付费用户 Max → 建议 Max；免费用户 → 建议 Starter；测试邮箱/封禁不进入自动名单
    let preview = inc::preview_candidates(&t.pool, started, 0, &[], &[], now)
        .await
        .unwrap();
    let cands = preview["candidates"].as_array().unwrap();
    assert_eq!(preview["total"], json!(2));
    let paid_c = cands
        .iter()
        .find(|c| c["tenant_id"] == json!(paid.0))
        .expect("paid 应在名单");
    assert_eq!(paid_c["suggested_tier"], json!("max"));
    assert_eq!(paid_c["tier"], json!("max"));
    assert_eq!(paid_c["basis"], json!("failed_jobs,runs"));
    assert_eq!(paid_c["evidence"], json!(3));
    let free_c = cands
        .iter()
        .find(|c| c["tenant_id"] == json!(free.0))
        .expect("free 应在名单");
    assert_eq!(free_c["suggested_tier"], json!("starter"));
    assert_eq!(free_c["basis"], json!("devices"));
    assert!(!cands.iter().any(|c| c["tenant_id"] == json!(admin.0)));
    assert!(!cands.iter().any(|c| c["tenant_id"] == json!(frozen.0)));
    assert!(!cands.iter().any(|c| c["tenant_id"] == json!(_test.0)));
    assert_eq!(preview["groups"].as_array().unwrap().len(), 2);
    // 只含指定依据
    let only_devices = inc::preview_candidates(&t.pool, started, 0, &["devices".into()], &[], now)
        .await
        .unwrap();
    assert_eq!(only_devices["total"], json!(1));
    assert_eq!(only_devices["candidates"][0]["tenant_id"], json!(free.0));
    // 手动追加（含管理员/测试账号）也会被自动名单过滤掉
    let extra = inc::preview_candidates(
        &t.pool,
        started,
        0,
        &["devices".into()],
        &[admin.0, paid.0],
        now,
    )
    .await
    .unwrap();
    assert_eq!(extra["total"], json!(2));
    assert!(
        !extra["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["tenant_id"] == json!(admin.0))
    );
    // 恢复时间早于开始时间被拒
    assert!(
        inc::preview_candidates(&t.pool, started, started - 1, &[], &[], now)
            .await
            .is_err()
    );

    // 3. 批量规则校验：只支持付费档、时长二选一、人数非空
    assert!(
        inc::create_batch(
            &t.pool,
            "admin@corp.example",
            event_id,
            "free",
            7,
            0,
            "all",
            "说明",
            "原因",
            &[paid.0],
            "",
            now
        )
        .await
        .is_err()
    );
    assert!(
        inc::create_batch(
            &t.pool,
            "admin@corp.example",
            event_id,
            "starter",
            7,
            0,
            "all",
            "",
            "原因",
            &[paid.0],
            "",
            now
        )
        .await
        .is_err()
    );
    assert!(
        inc::create_batch(
            &t.pool,
            "admin@corp.example",
            event_id,
            "starter",
            7,
            0,
            "all",
            "说明",
            "",
            &[paid.0],
            "",
            now
        )
        .await
        .is_err()
    );
    assert!(
        inc::create_batch(
            &t.pool,
            "admin@corp.example",
            event_id,
            "starter",
            0,
            0,
            "all",
            "说明",
            "原因",
            &[paid.0],
            "",
            now
        )
        .await
        .is_err()
    );
    assert!(
        inc::create_batch(
            &t.pool,
            "admin@corp.example",
            event_id,
            "starter",
            7,
            1,
            "all",
            "说明",
            "原因",
            &[paid.0],
            "",
            now
        )
        .await
        .is_err()
    );
    assert!(
        inc::create_batch(
            &t.pool,
            "admin@corp.example",
            event_id,
            "starter",
            7,
            0,
            "all",
            "说明",
            "原因",
            &[],
            "",
            now
        )
        .await
        .is_err()
    );
    assert!(
        inc::create_batch(
            &t.pool,
            "admin@corp.example",
            event_id,
            "starter",
            7,
            0,
            "all",
            "说明",
            "原因",
            &[frozen.0],
            "",
            now
        )
        .await
        .is_err()
    );
    assert!(
        inc::create_batch(
            &t.pool,
            "admin@corp.example",
            event_id,
            "starter",
            7,
            0,
            "all",
            "说明",
            "原因",
            &[admin.0],
            "",
            now
        )
        .await
        .is_err()
    );

    // 4. 建两个批次：付费用户补 Max 1 个月；免费用户补 Starter 7 天
    let b_paid = inc::create_batch(
        &t.pool,
        "admin@corp.example",
        event_id,
        "max",
        0,
        1,
        "paid",
        "对受影响期间无法同步的付费用户补偿 1 个月 Max。",
        "区域故障，按受影响时档位补偿",
        &[paid.0],
        "v1",
        now,
    )
    .await
    .unwrap();
    assert_eq!(b_paid.batch_key, format!("incident:{event_id}:paid:1"));
    assert!(b_paid.summary.contains("1 人 · 名单摘要 "));
    let b_free = inc::create_batch(
        &t.pool,
        "admin@corp.example",
        event_id,
        "starter",
        7,
        0,
        "free",
        "对受影响期间无法同步的免费用户补偿 7 天 Starter。",
        "区域故障，免费用户补 Starter",
        &[free.0, free.0],
        "v1",
        now,
    )
    .await
    .unwrap();
    assert_eq!(b_free.batch_key, format!("incident:{event_id}:free:2"));
    // 名单去重后 1 人
    let detail = inc::batch_detail(&t.pool, b_free.id).await.unwrap();
    assert_eq!(detail["recipients"].as_array().unwrap().len(), 1);
    assert_eq!(detail["needs_confirm"], json!(false));

    // 5. 发放批次：Max 批次接续当前会员有效期末（paid 原本还有 ~10 天），自然月 1 个月
    let run = inc::run_batch(&t.pool, "admin@corp.example", b_paid.id, false, now)
        .await
        .unwrap();
    assert_eq!(run["granted"], json!(1));
    assert_eq!(run["failed"], json!(0));
    assert_eq!(run["status"], json!("done"));
    let rec = &detail["recipients"][0];
    let _ = rec;
    let d_paid = inc::batch_detail(&t.pool, b_paid.id).await.unwrap();
    let r0 = &d_paid["recipients"][0];
    assert_eq!(r0["status"], json!("granted"));
    assert_eq!(r0["affected_tier"], json!("max"));
    let start = r0["starts_at"].as_i64().unwrap();
    let end = r0["ends_at"].as_i64().unwrap();
    // paid 的 Max 订阅还剩约 10 天，补偿应从原有效期末接续
    let max_end: i64 = sqlx::query_scalar(
        "SELECT ends_at FROM subscriptions WHERE tenant_id = ? AND source_ref = 'ord-max'",
    )
    .bind(paid.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert!(
        start >= max_end - 5,
        "补偿应从原有效期末接续，start={start} max_end={max_end}"
    );
    assert!(start > now + 9 * 86_400, "start={start} now={now}");
    assert!(end > start + 27 * 86_400, "自然月 1 个月，end={end}");
    assert!(r0["notified_at"].as_i64().unwrap() > 0);
    // 订阅与前缀：source=compensation，source_ref=incident:{batch}:{tenant}，不进订单表、不动首购
    let (src, sref, tier_s, sub_start, sub_end): (String, String, String, i64, i64) = sqlx::query_as(
        "SELECT source, source_ref, tier, starts_at, ends_at FROM subscriptions WHERE tenant_id = ? AND source = 'compensation'",
    )
    .bind(paid.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(src, "compensation");
    assert_eq!(sref, format!("{}:{}", b_paid.batch_key, paid.0));
    assert_eq!(tier_s, "max");
    assert_eq!((sub_start, sub_end), (start, end));
    let orders: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM billing_orders")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(orders, 0, "补偿不创建现金订单");
    // 有效档位；首购资格未被使用
    assert_eq!(
        membership::effective_tier(&t.pool, paid, now)
            .await
            .unwrap(),
        Tier::Max
    );
    let ev: (String, i64) = sqlx::query_as(
        "SELECT kind, days FROM membership_events WHERE tenant_id = ? AND kind = 'compensation'",
    )
    .bind(paid.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(ev.0, "compensation");
    assert_eq!(ev.1, 30, "1 个月按 30 天记流水");

    // 通知：站内通知有故障时间/补偿时长/起止/会员权益/到期后规则
    let notice: (String, String, Option<i64>) = sqlx::query_as(
        "SELECT title, body, read_at FROM user_notices WHERE tenant_id = ? AND dedup = ?",
    )
    .bind(paid.0)
    .bind(format!("incident:{}:{}", b_paid.id, paid.0))
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert!(notice.0.contains("Max"));
    assert!(notice.1.contains("Step 同步服务中断"), "{}", notice.1);
    assert!(notice.1.contains("1 个月 Max"), "{}", notice.1);
    assert!(notice.1.contains("到期后按 Free 规则执行"), "{}", notice.1);
    assert!(notice.1.contains("不自动续费"), "{}", notice.1);
    assert!(
        notice
            .1
            .contains("对受影响期间无法同步的付费用户补偿 1 个月 Max"),
        "{}",
        notice.1
    );
    assert!(
        !notice.1.contains("。。"),
        "公开说明句号不应重复：{}",
        notice.1
    );
    assert!(notice.2.is_none(), "新通知未读");

    // 6. 统计：成功 1、通知 1、未读 1；对应 user_notices 读掉后未读归零
    let stats = inc::batch_stats(&t.pool, b_paid.id).await.unwrap();
    assert_eq!(stats["total"], json!(1));
    assert_eq!(stats["granted"], json!(1));
    assert_eq!(stats["failed"], json!(0));
    assert_eq!(stats["notified"], json!(1));
    assert_eq!(stats["unread"], json!(1));
    sqlx::query("UPDATE user_notices SET read_at = ? WHERE tenant_id = ? AND dedup = ?")
        .bind(now + 10)
        .bind(paid.0)
        .bind(format!("incident:{}:{}", b_paid.id, paid.0))
        .execute(&t.pool)
        .await
        .unwrap();
    let stats = inc::batch_stats(&t.pool, b_paid.id).await.unwrap();
    assert_eq!(stats["unread"], json!(0));

    // 7. 幂等：同批次再次发放不重复加时长
    let before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM subscriptions WHERE tenant_id = ?")
        .bind(paid.0)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    let rerun = inc::run_batch(&t.pool, "admin@corp.example", b_paid.id, false, now)
        .await
        .unwrap();
    assert_eq!(rerun["granted"], json!(0));
    assert_eq!(rerun["skipped"], json!(1));
    let after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM subscriptions WHERE tenant_id = ?")
        .bind(paid.0)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(before, after);

    // 8. 失败重试只补失败项：free 的订阅已存在同 source_ref（模拟上次发放后中断），
    //    名单状态重置为 failed 后备注重试，只对失败项发放并成功；已成功的 paid 不被触碰
    let free_run = inc::run_batch(&t.pool, "admin@corp.example", b_free.id, false, now)
        .await
        .unwrap();
    assert_eq!(free_run["granted"], json!(1));
    let end_free: i64 = sqlx::query_scalar(
        "SELECT ends_at FROM subscriptions WHERE tenant_id = ? AND source = 'compensation'",
    )
    .bind(free.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert!(end_free >= now + 7 * 86_400 - 5 && end_free <= now + 7 * 86_400 + 5);
    // 构造一个失败项：给 paid 再加一个不存在的订阅来源导致冲突？改为直接造一个失败名单项
    let b_retry = inc::create_batch(
        &t.pool,
        "admin@corp.example",
        event_id,
        "starter",
        3,
        0,
        "retry",
        "重试演示批次。",
        "重试演示",
        &[paid.0, free.0],
        "v1",
        now,
    )
    .await
    .unwrap();
    // 先让 paid 的发放失败一次：在事务里会因 subscriptions 唯一约束冲突……这里改用直接模拟：
    // 把 paid 预插入同 source_ref 的订阅 → grant_subscription 报「同一个来源重复发放」
    sqlx::query(
        "INSERT INTO subscriptions (tenant_id, tier, status, source, source_ref, starts_at, ends_at, created_at) \
         VALUES (?, 'starter', 'active', 'compensation', ?, ?, ?, ?)",
    )
    .bind(paid.0)
    .bind(format!("{}:{}", b_retry.batch_key, paid.0))
    .bind(now)
    .bind(now + 3 * 86_400)
    .bind(now)
    .execute(&t.pool)
    .await
    .unwrap();
    let r1 = inc::run_batch(&t.pool, "admin@corp.example", b_retry.id, false, now)
        .await
        .unwrap();
    assert_eq!(r1["granted"], json!(1), "free 成功");
    assert_eq!(r1["failed"], json!(1), "paid 因同来源已存在而失败");
    assert_eq!(r1["status"], json!("partial"));
    let d = inc::batch_detail(&t.pool, b_retry.id).await.unwrap();
    let failed_row = d["recipients"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["tenant_id"] == json!(paid.0))
        .unwrap();
    assert_eq!(failed_row["status"], json!("failed"));
    assert!(
        failed_row["error"].as_str().unwrap().contains("重复发放"),
        "{}",
        failed_row["error"]
    );
    assert_eq!(failed_row["attempts"], json!(1));
    // 清理障碍后重试：只补 paid，free 不再重复加时长
    sqlx::query("DELETE FROM subscriptions WHERE tenant_id = ? AND source_ref = ?")
        .bind(paid.0)
        .bind(format!("{}:{}", b_retry.batch_key, paid.0))
        .execute(&t.pool)
        .await
        .unwrap();
    let free_end_before: i64 =
        sqlx::query_scalar("SELECT MAX(ends_at) FROM subscriptions WHERE tenant_id = ?")
            .bind(free.0)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    let r2 = inc::retry_batch(&t.pool, "admin@corp.example", b_retry.id, now)
        .await
        .unwrap();
    assert_eq!(r2["granted"], json!(1));
    assert_eq!(r2["failed"], json!(0));
    assert_eq!(r2["skipped"], json!(1));
    assert_eq!(r2["status"], json!("done"));
    let free_end_after: i64 =
        sqlx::query_scalar("SELECT MAX(ends_at) FROM subscriptions WHERE tenant_id = ?")
            .bind(free.0)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(free_end_before, free_end_after, "已成功的项不重复发放");
    let d2 = inc::batch_detail(&t.pool, b_retry.id).await.unwrap();
    let paid_row = d2["recipients"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["tenant_id"] == json!(paid.0))
        .unwrap();
    assert_eq!(paid_row["status"], json!("granted"));
    assert_eq!(paid_row["attempts"], json!(2));
    // 没有失败项时再重试被拒
    assert!(
        inc::retry_batch(&t.pool, "admin@corp.example", b_retry.id, now)
            .await
            .is_err()
    );

    // 9. 导出 CSV
    let csv = inc::export_batch_csv(&t.pool, b_paid.id).await.unwrap();
    let lines: Vec<&str> = csv.lines().collect();
    assert!(lines[0].starts_with("batch_key,incident_id,tenant_id,email,"));
    assert_eq!(lines.len(), 2);
    assert!(lines[1].contains("paid@corp.example"));
    assert!(lines[1].contains("max"));
    assert!(lines[1].contains("granted"));
    assert!(lines[1].contains(",yes,"), "已通知");
    assert!(lines[1].ends_with(",yes,yes"), "已通知且已读：{}", lines[1]);

    // 10. 用户侧补偿记录
    let mine = inc::my_compensations(&t.pool, paid, 10).await.unwrap();
    let items = mine["items"].as_array().unwrap();
    assert!(items.len() >= 2);
    assert!(items.iter().any(
        |i| i["incident_title"] == json!("Step 同步服务中断") && i["tier_name"] == json!("Max")
    ));

    // 11. 事件恢复与关闭：关闭后不能再建批次
    let upd = inc::update_incident(
        &t.pool,
        "admin@corp.example",
        event_id,
        Some(now - 60),
        None,
        Some("上游证书过期"),
        Some("已更换证书"),
        Some("值班"),
        None,
        None,
        now,
    )
    .await
    .unwrap();
    assert_eq!(upd["status"], json!("resolved"));
    inc::close_incident(&t.pool, "admin@corp.example", event_id, now)
        .await
        .unwrap();
    assert!(
        inc::close_incident(&t.pool, "admin@corp.example", event_id, now)
            .await
            .is_err()
    );
    assert!(
        inc::create_batch(
            &t.pool,
            "admin@corp.example",
            event_id,
            "starter",
            1,
            0,
            "x",
            "说明",
            "原因",
            &[paid.0],
            "",
            now
        )
        .await
        .is_err()
    );

    // 12. 审计写入
    let actions: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT action FROM audit WHERE action LIKE 'service.incident.%' ORDER BY action",
    )
    .fetch_all(&t.pool)
    .await
    .unwrap();
    for a in [
        "service.incident.batch.create",
        "service.incident.batch.run",
        "service.incident.close",
        "service.incident.create",
        "service.incident.update",
    ] {
        assert!(
            actions.iter().any(|x| x == a),
            "缺少审计动作 {a}：{actions:?}"
        );
    }
    let _ = admin;
}

#[tokio::test]
async fn large_batch_requires_confirm_and_manual_compensation_is_idempotent() {
    let t = setup().await;
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    let now = chrono::Utc::now().timestamp();
    let _admin = member(&t, "admin@corp.example", true).await;
    let mut ids = Vec::new();
    for i in 0..55 {
        let m = member(&t, &format!("u{i}@corp.example"), false).await;
        ids.push(m.0);
    }
    let event_id = inc::create_incident(
        &t.pool,
        "admin@corp.example",
        "云端大面积不可用",
        "global",
        now - 7200,
        0,
        "",
        "",
        "值班",
        "补偿说明",
        "",
        now,
    )
    .await
    .unwrap();
    let batch = inc::create_batch(
        &t.pool,
        "admin@corp.example",
        event_id,
        "starter",
        7,
        0,
        "all",
        "大面积故障补偿 7 天 Starter。",
        "大面积故障",
        &ids,
        "v1",
        now,
    )
    .await
    .unwrap();
    let detail = inc::batch_detail(&t.pool, batch.id).await.unwrap();
    assert_eq!(detail["needs_confirm"], json!(true));
    // 未确认：拒绝且不发放
    let err = inc::run_batch(&t.pool, "admin@corp.example", batch.id, false, now)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("二次确认"), "{err}");
    let granted: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM subscriptions WHERE source = 'compensation'")
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(granted, 0);
    // 确认后发放 55 人
    let run = inc::run_batch(&t.pool, "admin@corp.example", batch.id, true, now)
        .await
        .unwrap();
    assert_eq!(run["granted"], json!(55));
    assert_eq!(run["failed"], json!(0));
    let stats = inc::batch_stats(&t.pool, batch.id).await.unwrap();
    assert_eq!(stats["total"], json!(55));
    assert_eq!(stats["notified"], json!(55));
    assert_eq!(stats["unread"], json!(55));
    // 总时长 >= 30 天/人且人数 > 5 也需确认
    let big = inc::create_batch(
        &t.pool,
        "admin@corp.example",
        event_id,
        "plus",
        30,
        0,
        "big",
        "长期中断补偿 30 天 Plus。",
        "核心任务长期中断",
        &ids[..6],
        "v1",
        now,
    )
    .await
    .unwrap();
    assert_eq!(
        inc::batch_detail(&t.pool, big.id).await.unwrap()["needs_confirm"],
        json!(true)
    );
    assert!(
        inc::run_batch(&t.pool, "admin@corp.example", big.id, false, now)
            .await
            .is_err()
    );

    // 单用户手工补偿：必须原因 + 事件或工单；同键幂等；不生成订单
    let one = TenantId(ids[0]);
    assert!(
        inc::manual_compensate(
            &t.pool,
            "admin@corp.example",
            one.0,
            "plus",
            2,
            0,
            "",
            Some(event_id),
            "",
            "",
            now
        )
        .await
        .is_err()
    );
    assert!(
        inc::manual_compensate(
            &t.pool,
            "admin@corp.example",
            one.0,
            "plus",
            2,
            0,
            "影响 2 天",
            None,
            "",
            "",
            now
        )
        .await
        .is_err()
    );
    assert!(
        inc::manual_compensate(
            &t.pool,
            "admin@corp.example",
            one.0,
            "free",
            2,
            0,
            "影响 2 天",
            Some(event_id),
            "",
            "",
            now
        )
        .await
        .is_err()
    );
    let m = inc::manual_compensate(
        &t.pool,
        "admin@corp.example",
        one.0,
        "plus",
        2,
        0,
        "影响 2 天",
        Some(event_id),
        "T-123",
        "人工补偿说明",
        now,
    )
    .await
    .unwrap();
    assert_eq!(m["already"], json!(false));
    assert_eq!(m["days"], json!(2));
    let again = inc::manual_compensate(
        &t.pool,
        "admin@corp.example",
        one.0,
        "plus",
        2,
        0,
        "影响 2 天",
        Some(event_id),
        "T-123",
        "人工补偿说明",
        now,
    )
    .await
    .unwrap();
    assert_eq!(again["already"], json!(true));
    assert_eq!(again["ends_at"], m["ends_at"]);
    // 只多出一条补偿订阅（来自 manual；batch 的那条另算）
    let subs: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM subscriptions WHERE tenant_id = ? AND source_ref LIKE 'manual:%'",
    )
    .bind(one.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(subs, 1);
    let notice: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_notices WHERE tenant_id = ? AND dedup LIKE 'compensation:manual:%'",
    )
    .bind(one.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(notice, 1);
    // 测试/管理员账号不参与手工补偿
    let admin_id: i64 = tenant_id_of(&t, "admin@corp.example").await;
    assert!(
        inc::manual_compensate(
            &t.pool,
            "admin@corp.example",
            admin_id,
            "plus",
            2,
            0,
            "测试",
            Some(event_id),
            "",
            "",
            now
        )
        .await
        .is_err()
    );
    // 审计记录单用户补偿
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit WHERE action = 'service.incident.compensate'",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn incident_routes_check_admin_and_return_overview_detail_export() {
    let t = setup().await;
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    let now = chrono::Utc::now().timestamp();
    let _admin = member(&t, "admin@corp.example", true).await;
    let user = member(&t, "user@corp.example", false).await;
    let user_token = app_login(&t.app, "user@corp.example", "password-123").await;
    let admin_token = app_login(&t.app, "admin@corp.example", "password-123").await;

    // 普通用户 403（POST 路由需要能通过 JSON 反序列化，才能进入处理器的管理员校验）
    let denied: Vec<(&str, Value)> = vec![
        ("GET", Value::Null),
        (
            "POST /api/app/admin/service-incidents",
            json!({"title": "x", "scope": "single", "started_at": now - 10}),
        ),
        (
            "POST /api/app/admin/service-incidents/candidates",
            json!({"started_at": now - 10}),
        ),
        (
            "POST /api/app/admin/service-incidents/batches",
            json!({"incident_id": 1, "tier": "starter", "days": 1, "reason": "x", "tenant_ids": [1]}),
        ),
        (
            "POST /api/app/admin/service-incidents/compensate",
            json!({"tenant_id": 1, "tier": "starter", "days": 1, "reason": "x"}),
        ),
    ];
    for (key, body) in &denied {
        let res = if *key == "GET" {
            send(
                &t.app,
                auth_get("/api/app/admin/service-incidents".into(), &user_token),
            )
            .await
        } else {
            let uri = key.strip_prefix("POST ").unwrap();
            send(&t.app, auth_post(uri.into(), &user_token, body.clone())).await
        };
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{key}");
    }

    // 管理员创建事件：空标题 400
    let res = send(
        &t.app,
        auth_post(
            "/api/app/admin/service-incidents".into(),
            &admin_token,
            json!({"title": "", "started_at": now - 100}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let res = send(
        &t.app,
        auth_post(
            "/api/app/admin/service-incidents".into(),
            &admin_token,
            json!({"title": "API 超时", "scope": "single", "started_at": now - 600, "root_cause": "依赖超时"}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let created = body_json(res).await;
    let id = created["id"].as_i64().unwrap();

    // 候选名单（手动追加 user）
    let res = send(
        &t.app,
        auth_post(
            "/api/app/admin/service-incidents/candidates".into(),
            &admin_token,
            json!({"started_at": now - 600, "include": ["failed_jobs"], "tenant_ids": [user.0]}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let cand = body_json(res).await;
    assert_eq!(cand["total"], json!(1));
    assert_eq!(cand["candidates"][0]["basis"], json!("manual"));

    // 创建批次并发放
    let res = send(
        &t.app,
        auth_post(
            "/api/app/admin/service-incidents/batches".into(),
            &admin_token,
            json!({
                "incident_id": id,
                "tier": "starter",
                "days": 3,
                "scope": "one",
                "public_note": "API 超时补偿 3 天 Starter。",
                "reason": "单次接口超时影响",
                "tenant_ids": [user.0],
            }),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let created_batch = body_json(res).await;
    let bid = created_batch["batch"]["id"].as_i64().unwrap();

    let res = send(
        &t.app,
        auth_post(
            format!("/api/app/admin/service-incidents/batches/{bid}/run"),
            &admin_token,
            json!({}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let run = body_json(res).await;
    assert_eq!(run["granted"], json!(1));

    // 概览
    let res = send(
        &t.app,
        auth_get("/api/app/admin/service-incidents".into(), &admin_token),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let ov = body_json(res).await;
    assert!(
        ov["incidents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["id"] == json!(id) && i["batch_count"] == json!(1))
    );
    let b = ov["batches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["id"] == json!(bid))
        .unwrap();
    assert_eq!(b["stats"]["granted"], json!(1));
    assert_eq!(b["stats"]["notified"], json!(1));
    assert!(ov["scopes"].as_array().unwrap().len() == 4);

    // 批次明细 & 导出
    let res = send(
        &t.app,
        auth_get(
            format!("/api/app/admin/service-incidents/batches/{bid}"),
            &admin_token,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let d = body_json(res).await;
    assert_eq!(d["recipients"][0]["email"], json!("user@corp.example"));
    assert_eq!(d["recipients"][0]["unread"], json!(true));
    let res = send(
        &t.app,
        auth_get(
            format!("/api/app/admin/service-incidents/batches/{bid}/export"),
            &admin_token,
        ),
    )
    .await;
    let ex = body_json(res).await;
    assert!(ex["csv"].as_str().unwrap().contains("user@corp.example"));
    assert_eq!(ex["format"], json!("csv"));
    // format=json 返回结构化名单，不再把 CSV 文本塞进 json 字段
    let res = send(
        &t.app,
        auth_get(
            format!("/api/app/admin/service-incidents/batches/{bid}/export?format=json"),
            &admin_token,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let ex_json = body_json(res).await;
    assert_eq!(ex_json["format"], json!("json"));
    assert_eq!(ex_json["rows"], json!(1));
    assert_eq!(
        ex_json["recipients"][0]["email"],
        json!("user@corp.example")
    );
    assert!(ex_json.get("csv").is_none());
    let res = send(
        &t.app,
        auth_get(
            format!("/api/app/admin/service-incidents/batches/{bid}/export?format=xml"),
            &admin_token,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // 用户侧补偿记录 + 通知已读后未读归零
    let res = send(
        &t.app,
        auth_get("/api/app/compensations".into(), &user_token),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let mine = body_json(res).await;
    assert_eq!(mine["items"].as_array().unwrap().len(), 1);
    assert_eq!(mine["items"][0]["tier_name"], json!("Starter"));
    assert_eq!(mine["items"][0]["unread"], json!(true));
    let notice_id: i64 =
        sqlx::query_scalar("SELECT id FROM user_notices WHERE tenant_id = ? AND dedup = ?")
            .bind(user.0)
            .bind(format!("incident:{bid}:{}", user.0))
            .fetch_one(&t.pool)
            .await
            .unwrap();
    let res = send(
        &t.app,
        auth_post(
            format!("/api/app/notices/{notice_id}/read"),
            &user_token,
            json!({}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let res = send(
        &t.app,
        auth_get(
            "/api/app/admin/service-incidents/batches/".to_string() + &bid.to_string(),
            &admin_token,
        ),
    )
    .await;
    let d = body_json(res).await;
    assert_eq!(d["recipients"][0]["unread"], json!(false));

    // 手动补偿路由：缺原因 400
    let res = send(
        &t.app,
        auth_post(
            "/api/app/admin/service-incidents/compensate".into(),
            &admin_token,
            json!({"tenant_id": user.0, "tier": "plus", "days": 2, "reason": "", "incident_id": id}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // 更新事件：恢复时间
    let res = send(
        &t.app,
        auth_post(
            format!("/api/app/admin/service-incidents/{id}/update"),
            &admin_token,
            json!({"ended_at": now - 60, "recovery_note": "已恢复", "close": false}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["status"], json!("resolved"));
    let res = send(
        &t.app,
        auth_post(
            format!("/api/app/admin/service-incidents/{id}/update"),
            &admin_token,
            json!({"close": true}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);

    // 普通用户仍看不到补偿以外的管理接口
    let _ = now;
}
