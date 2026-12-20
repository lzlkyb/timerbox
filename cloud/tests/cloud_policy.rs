//! 凭据隔离、站点配额、密钥轮换，以及网页触发与调度。

mod common;
use common::*;

// ---------- 凭据隔离、配额、轮换 ----------

#[tokio::test]
async fn credentials_never_cross_tenants() {
    let t = setup().await;
    let origin = "https://api.example.com";
    let dev = cloud_device(&t, "site-checkin", Some("conn-1")).await;
    credentials::upsert(
        &t.pool,
        &t.keys,
        t.tenant,
        dev.device_id,
        "测试机",
        &newapi_input(origin),
    )
    .await
    .unwrap();
    let other = auth::create_tenant(&t.pool, "b@example.com", "password-123", false)
        .await
        .unwrap();
    assert!(
        credentials::open(
            &t.pool,
            &t.keys,
            other,
            dev.device_id,
            credentials::KIND_NEWAPI,
            "conn-1"
        )
        .await
        .unwrap()
        .is_none()
    );
    assert!(credentials::list(&t.pool, other).await.unwrap().is_empty());
    assert!(
        !credentials::revoke(
            &t.pool,
            other,
            Some(dev.device_id),
            "b",
            credentials::KIND_NEWAPI,
            "conn-1"
        )
        .await
        .unwrap()
    );
    assert_eq!(credentials::count(&t.pool, t.tenant).await.unwrap(), 1);

    // 密文里不出现明文；库被读走也拿不到令牌
    let blob: Vec<u8> = sqlx::query_scalar("SELECT ciphertext FROM credentials")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert!(!blob.windows(3).any(|w| w == b"tok"));
}

#[tokio::test]
async fn free_plan_quotas_are_enforced() {
    let t = setup().await;
    sqlx::query("UPDATE tenants SET plan = 'free' WHERE id = ?")
        .bind(t.tenant.0)
        .execute(&t.pool)
        .await
        .unwrap();
    // 会员开关打开后，Free 档按新方案 1 任务 / 3 账号 / 30 次执行。
    settings::set(&t.pool, timerbox_cloud::membership::ENABLED, "1")
        .await
        .unwrap();
    let dev = cloud_device(&t, "site-checkin", Some("conn-1")).await;
    let limit = timerbox_cloud::quota::limits("free").credentials;
    for i in 0..limit {
        let mut input = newapi_input("https://api.example.com");
        input.subject = format!("conn-{i}");
        credentials::upsert(&t.pool, &t.keys, t.tenant, dev.device_id, "测试机", &input)
            .await
            .unwrap();
    }
    let mut extra = newapi_input("https://api.example.com");
    extra.subject = "conn-overflow".into();
    assert!(
        timerbox_cloud::quota::check_credentials(&t.pool, t.tenant, 1)
            .await
            .is_err()
    );
    // 覆盖已有主体不占新名额
    assert!(
        timerbox_cloud::quota::check_credentials(&t.pool, t.tenant, 0)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn key_rotation_keeps_every_credential_readable() {
    let (t, _shared) = newapi_ready().await;
    let before: Vec<u8> = sqlx::query_scalar(
        "SELECT ciphertext FROM credentials WHERE tenant_id = ? AND subject = 'conn-1'",
    )
    .bind(t.tenant.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    let (n, version) = rotation::rotate(&t.pool, &t.keys).await.unwrap();
    assert_eq!((n, version), (1, 2));
    let after: Vec<u8> = sqlx::query_scalar(
        "SELECT ciphertext FROM credentials WHERE tenant_id = ? AND subject = 'conn-1'",
    )
    .bind(t.tenant.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_ne!(before, after, "轮换后密文应该变化");
    let opened = credentials::open(
        &t.pool,
        &t.keys,
        t.tenant,
        device_id_of(&t).await,
        credentials::KIND_NEWAPI,
        "conn-1",
    )
    .await
    .unwrap()
    .expect("轮换后仍应能解出");
    assert_eq!(opened.payload["user_id"], 7);
    // 新上传的凭据直接用新版本封
    let mut input = newapi_input("https://api.example.com");
    input.subject = "conn-2".into();
    credentials::upsert(
        &t.pool,
        &t.keys,
        t.tenant,
        device_id_of(&t).await,
        "测试机",
        &input,
    )
    .await
    .unwrap();
    let v: i64 = sqlx::query_scalar(
        "SELECT key_version FROM credentials WHERE tenant_id = ? AND subject = 'conn-2'",
    )
    .bind(t.tenant.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(v, 2);
}

#[tokio::test]
async fn device_credential_api_round_trips_without_leaking() {
    let t = setup().await;
    let code = device::new_pairing_code(&t.pool, t.tenant).await.unwrap();
    let paired = device::pair(&t.pool, &code, "测试机")
        .await
        .unwrap()
        .unwrap();
    // 回环地址不需要 DNS，测试不依赖外网解析
    let input = newapi_input("https://127.0.0.1:1");
    let res = send(
        &t.app,
        device_req(
            &paired.token,
            Request::builder()
                .method("POST")
                .uri("/api/device/credentials")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&input).unwrap()))
                .unwrap(),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK, "{}", body_text(res).await);
    let res = send(
        &t.app,
        device_req(
            &paired.token,
            Request::builder()
                .uri("/api/device/credentials")
                .body(Body::empty())
                .unwrap(),
        ),
    )
    .await;
    let text = body_text(res).await;
    assert!(text.contains("主账号"));
    assert!(!text.contains("\"tok\""), "列表里不能出现令牌明文：{text}");
    let res = send(
        &t.app,
        device_req(
            &paired.token,
            Request::builder()
                .method("DELETE")
                .uri(format!(
                    "/api/device/credentials/{}/conn-1",
                    credentials::KIND_NEWAPI
                ))
                .body(Body::empty())
                .unwrap(),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(credentials::count(&t.pool, t.tenant).await.unwrap(), 0);
    // 撤销这件事进了审计
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit WHERE tenant_id = ? AND action = 'credential.revoke'",
    )
    .bind(t.tenant.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn disabled_tenant_loses_device_access() {
    let t = setup().await;
    let code = device::new_pairing_code(&t.pool, t.tenant).await.unwrap();
    let paired = device::pair(&t.pool, &code, "测试机")
        .await
        .unwrap()
        .unwrap();
    sqlx::query("UPDATE tenants SET status = 'disabled' WHERE id = ?")
        .bind(t.tenant.0)
        .execute(&t.pool)
        .await
        .unwrap();
    let res = send(
        &t.app,
        device_req(
            &paired.token,
            Request::builder()
                .method("POST")
                .uri("/api/device/heartbeat")
                .body(Body::empty())
                .unwrap(),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

/// 封禁要即时生效：被封的租户，云端不再替它补作业，已经排下的也不执行；
/// 解封后接着跑。期间不去碰站点，也不产生运行记录。
#[tokio::test]
async fn banned_tenant_stops_cloud_execution_until_unbanned() {
    let (t, shared) = newapi_ready().await;
    // 封禁前就排下、还没轮到执行的今天的作业
    let today = (chrono::Utc::now() + chrono::Duration::hours(8))
        .date_naive()
        .to_string();
    sqlx::query(
        "INSERT INTO cloud_jobs (id, tenant_id, device_id, task_local_id, kind, business_day, \
         status, attempts, run_at, trigger, detail, updated_at) \
         VALUES ('job-early', ?, ?, 'site-checkin-1', 'site-checkin', ?, 'queued', 0, 1, 'schedule', '', 1)",
    )
    .bind(t.tenant.0)
    .bind(device_id_of(&t).await)
    .bind(&today)
    .execute(&t.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE tenants SET status = 'disabled' WHERE id = ?")
        .bind(t.tenant.0)
        .execute(&t.pool)
        .await
        .unwrap();

    assert_eq!(executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap(), 0);
    {
        let m = shared.lock().unwrap();
        assert_eq!((m.gets, m.posts), (0, 0), "封禁期间不能去碰站点");
    }
    assert!(run_outcomes(&t).await.is_empty(), "封禁期间不产生运行记录");
    let jobs: Vec<(String, String)> =
        sqlx::query_as("SELECT task_local_id, status FROM cloud_jobs WHERE tenant_id = ?")
            .bind(t.tenant.0)
            .fetch_all(&t.pool)
            .await
            .unwrap();
    assert_eq!(jobs, [("site-checkin-1".to_string(), "queued".to_string())]);

    sqlx::query("UPDATE tenants SET status = 'active' WHERE id = ?")
        .bind(t.tenant.0)
        .execute(&t.pool)
        .await
        .unwrap();
    assert_eq!(executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap(), 1);
    assert_eq!(shared.lock().unwrap().posts, 1);
    assert_eq!(run_outcomes(&t).await, ["checked-in"]);
}

// ---------- 网页触发与调度 ----------

#[tokio::test]
async fn web_trigger_runs_a_cloud_task_once() {
    let (t, shared) = newapi_ready().await;
    let (session, csrf) = login(&t).await;
    // 还没到计划时间也不会重复建作业：先手动触发
    sqlx::query("DELETE FROM cloud_jobs")
        .execute(&t.pool)
        .await
        .unwrap();
    let res = send(
        &t.app,
        web_form(
            &session,
            &csrf,
            "/trigger",
            format!(
                "device={}&task=site-checkin-1&_csrf={csrf}",
                device_id_of(&t).await
            ),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK, "云端任务触发应返回提示页");
    assert!(body_text(res).await.contains("已排进云端队列"));
    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    assert_eq!(run_outcomes(&t).await, ["checked-in"]);

    let res = send(
        &t.app,
        web_form(
            &session,
            &csrf,
            "/trigger",
            format!(
                "device={}&task=site-checkin-1&_csrf={csrf}",
                device_id_of(&t).await
            ),
        ),
    )
    .await;
    assert!(body_text(res).await.contains("今天已经执行过"));
    assert_eq!(shared.lock().unwrap().posts, 1);
}

/// 同一个计划时间点一天只建一条作业（这里是单时间点的默认任务，多时间点各建一条
/// 由 `executor::tests::due_slot_is_the_latest_passed_time` 覆盖）。
#[tokio::test]
async fn one_job_per_schedule_slot_per_business_day() {
    let (t, shared) = newapi_ready().await;
    for _ in 0..3 {
        executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    }
    let jobs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM cloud_jobs")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(jobs, 1);
    assert_eq!(shared.lock().unwrap().posts, 1);
}
