use super::*;
use crate::{credentials::CredentialInput, daily::Site, device};
use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use serde_json::json;
use std::sync::Mutex;

#[tokio::test]
async fn scheduled_accounts_run_independently_and_recheck_only() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = crate::config::for_tests(dir.path().join("db"), dir.path().join("key"));
    let pool = crate::db::connect(&cfg.db).await.unwrap();
    let tenant = auth::create_tenant(&pool, "test@example.org", "password-123", false)
        .await
        .unwrap();
    let keys = Keyring::new([1; 32]);
    let code = device::new_pairing_code(&pool, tenant).await.unwrap();
    let dev = device::pair(&pool, &code, "测试机")
        .await
        .unwrap()
        .unwrap()
        .auth;
    let writes = Arc::new(Mutex::new(Vec::<String>::new()));
    let mut app = Router::new();
    let mut tasks = Vec::new();
    for site in [Site::Workbuddy, Site::Xingchi] {
        let reads = writes.clone();
        let status = move |headers: HeaderMap| async move {
            let token = headers["authorization"].to_str().unwrap();
            if token.ends_with("expired") {
                return (StatusCode::UNAUTHORIZED, Json(json!({})));
            }
            let done = token.ends_with("good") && reads.lock().unwrap().iter().any(|s| s == token);
            let data = match site {
                Site::Workbuddy => json!({"active":true,"today_checked_in":done}),
                Site::Xingchi => json!({"enabled":true,"claimed_today":done}),
            };
            (StatusCode::OK, Json(json!({"code":0,"data":data})))
        };
        let count = writes.clone();
        let claim = move |headers: HeaderMap| async move {
            let token = headers["authorization"].to_str().unwrap();
            assert!(token.contains(site.id()));
            count.lock().unwrap().push(token.into());
            Json(json!({"code":0}))
        };
        app = match site {
            Site::Workbuddy => app
                .route("/v2/billing/meter/checkin-activity-status", post(status))
                .route("/v2/billing/meter/daily-checkin", post(claim)),
            Site::Xingchi => app.route("/api/v1/user/checkin", get(status).post(claim)),
        };
        for alias in ["good", "expired", "pending"] {
            let id = format!("{}-{alias}", site.id());
            let input = CredentialInput {
                kind: site.credential().into(),
                subject: id.clone(),
                label: alias.into(),
                origin: site.origin().into(),
                payload: json!({"token":format!("mock-{id}")}),
            };
            credentials::upsert(&pool, &keys, tenant, dev.device_id, "test", &input)
                .await
                .unwrap();
            tasks.push(device::SnapshotTask {
                local_id: id,
                kind: site.kind().into(),
                name: alias.into(),
                executor: "cloud".into(),
                enabled: true,
                schedule: json!({"times":["00:00"]}),
                template_id: None,
                connection_local_id: None,
                cloud_capable: true,
                updated_at: 0,
                timezone: "Asia/Shanghai".into(),
            });
        }
    }
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    cfg.daily_mock = Some(format!("http://{}", socket.local_addr().unwrap()));
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    device::replace_snapshot(&pool, &dev, &tasks).await.unwrap();
    assert_eq!(tick(&pool, &keys, &cfg).await.unwrap(), 6);
    assert_eq!(tick(&pool, &keys, &cfg).await.unwrap(), 0);
    for job in recent_jobs(&pool, tenant, 10).await.unwrap() {
        assert!(!job.detail.contains("mock-"));
        let expected = if job.task_local_id.ends_with("good") {
            "done"
        } else if job.task_local_id.ends_with("expired") {
            "needs_auth"
        } else {
            "uncertain"
        };
        assert_eq!(job.status, expected, "{} {}", job.task_local_id, job.detail);
    }
    assert_eq!(writes.lock().unwrap().len(), 4);
    sqlx::query("DELETE FROM cloud_jobs")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(tick(&pool, &keys, &cfg).await.unwrap(), 6);
    assert_eq!(writes.lock().unwrap().len(), 4);
}

/// 长作业执行期间靠心跳续期：即使原定僵死阈值已过，`reclaim_stale` 也不能把它
/// 放回队列重跑；心跳停了（进程挂了）才按原阈值回收。
#[tokio::test]
async fn heartbeat_keeps_long_job_from_being_reclaimed_as_stale() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = crate::config::for_tests(dir.path().join("db"), dir.path().join("key"));
    let pool = crate::db::connect(&cfg.db).await.unwrap();
    let tenant = auth::create_tenant(&pool, "long@example.org", "password-123", false)
        .await
        .unwrap();
    let keys = Keyring::new([3; 32]);
    let code = device::new_pairing_code(&pool, tenant).await.unwrap();
    let dev = device::pair(&pool, &code, "长作业机")
        .await
        .unwrap()
        .unwrap()
        .auth;
    let input = CredentialInput {
        kind: Site::Workbuddy.credential().into(),
        subject: "long-1".into(),
        label: "long".into(),
        origin: Site::Workbuddy.origin().into(),
        payload: json!({"token": "mock-good"}),
    };
    credentials::upsert(&pool, &keys, tenant, dev.device_id, "test", &input)
        .await
        .unwrap();
    let task = device::SnapshotTask {
        local_id: "long-1".into(),
        kind: Site::Workbuddy.kind().into(),
        name: "长任务".into(),
        executor: "cloud".into(),
        enabled: true,
        schedule: json!({"times": ["00:00"]}),
        template_id: None,
        connection_local_id: None,
        cloud_capable: true,
        updated_at: 0,
        timezone: "Asia/Shanghai".into(),
    };
    // 站点读状态很慢：让作业跑超过一个心跳间隔；领取成功后状态翻成已签
    let signed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let read_signed = signed.clone();
    let write_signed = signed.clone();
    let app = Router::new()
        .route(
            "/v2/billing/meter/checkin-activity-status",
            post(move || {
                let signed = read_signed.clone();
                async move {
                    tokio::time::sleep(Duration::from_millis(800)).await;
                    (
                        StatusCode::OK,
                        Json(json!({
                            "code": 0,
                            "data": {
                                "active": true,
                                "today_checked_in": signed.load(std::sync::atomic::Ordering::SeqCst)
                            }
                        })),
                    )
                }
            }),
        )
        .route(
            "/v2/billing/meter/daily-checkin",
            post(move || {
                let signed = write_signed.clone();
                async move {
                    signed.store(true, std::sync::atomic::Ordering::SeqCst);
                    Json(json!({"code": 0}))
                }
            }),
        );
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    cfg.daily_mock = Some(format!("http://{}", socket.local_addr().unwrap()));
    tokio::spawn(async move {
        axum::serve(socket, app).await.unwrap();
    });
    device::replace_snapshot(&pool, &dev, &[task])
        .await
        .unwrap();

    seed_due_jobs(&pool).await.unwrap();
    let job = claim_due(&pool, 8)
        .await
        .unwrap()
        .into_iter()
        .next()
        .expect("应认领到一条作业");
    // 把 updated_at 拨到僵死阈值之前：没有心跳的话这一轮回收就会把它放回队列
    let stale = Utc::now().timestamp() - STALE_AFTER_SECS - 10;
    sqlx::query("UPDATE cloud_jobs SET updated_at = ? WHERE id = ?")
        .bind(stale)
        .bind(&job.id)
        .execute(&pool)
        .await
        .unwrap();

    let (run_pool, run_keys, run_cfg) = (pool.clone(), keys.clone(), cfg.clone());
    let running = tokio::spawn(async move {
        execute_with_heartbeat(
            &run_pool,
            &run_keys,
            &run_cfg,
            job,
            Duration::from_millis(40),
        )
        .await;
    });

    // 跑过几个心跳周期后：updated_at 被刷新，回收器抢不走
    tokio::time::sleep(Duration::from_millis(250)).await;
    let fresh: i64 =
        sqlx::query_scalar("SELECT updated_at FROM cloud_jobs WHERE task_local_id = 'long-1'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(
        fresh > stale,
        "执行期间心跳应刷新 updated_at（旧 {stale}，现 {fresh}）"
    );
    reclaim_stale(&pool).await.unwrap();
    let status: String =
        sqlx::query_scalar("SELECT status FROM cloud_jobs WHERE task_local_id = 'long-1'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status, "running", "有心跳的长作业不能被当成僵死回收");

    running.await.unwrap();
    let status: String =
        sqlx::query_scalar("SELECT status FROM cloud_jobs WHERE task_local_id = 'long-1'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status, "done");

    // 心跳停了的（进程挂了）：超过阈值仍按原逻辑回收
    sqlx::query(
        "UPDATE cloud_jobs SET status = 'running', updated_at = ? \
         WHERE task_local_id = 'long-1'",
    )
    .bind(stale)
    .execute(&pool)
    .await
    .unwrap();
    reclaim_stale(&pool).await.unwrap();
    let status: String =
        sqlx::query_scalar("SELECT status FROM cloud_jobs WHERE task_local_id = 'long-1'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status, "queued", "没有心跳的僵死作业仍要回收");
}
