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
                Site::Workbuddy | Site::WorkbuddyAi => {
                    json!({"active":true,"today_checked_in":done})
                }
                Site::Agentrouter | Site::AgentrouterClaim => unreachable!(),
                Site::Xingchi => json!({"enabled":true,"claimed_today":done}),
                Site::Minimax => json!({"days":[{"is_today":true,"status": if done {3} else {1}}]}),
                Site::Modelscope => {
                    json!({"Success":true,"Data":{"records": if done { json!([{"type":"EARN","gmt_created":"2026-12-20 08:00:00","rule_key":"daily_active","total_amount":200}]) } else { json!([]) }}})
                }
            };
            (StatusCode::OK, Json(json!({"code":0,"data":data})))
        };
        let count = writes.clone();
        let claim = move |headers: HeaderMap| async move {
            let token = headers["authorization"].to_str().unwrap();
            assert!(token.contains(site.id()));
            count.lock().unwrap().push(token.into());
            Json(json!({"code":0,"data":{"credit":10,"amount":300.5}}))
        };
        app = match site {
            Site::Workbuddy | Site::WorkbuddyAi => app
                .route("/v2/billing/meter/checkin-activity-status", post(status))
                .route("/v2/billing/meter/daily-checkin", post(claim))
                .route(
                    "/billing/meter/get-user-resource-summary",
                    post(|| async {
                        Json(json!({"code":0,"data":{"Packages":[
                            {"CycleRemainCapacity":"150.5","CapacityUnit":"credits"}
                        ]}}))
                    }),
                ),
            Site::Agentrouter | Site::AgentrouterClaim => unreachable!(),
            Site::Xingchi => app.route("/api/v1/user/checkin", get(status).post(claim)),
            Site::Minimax => app
                .route("/minimax-cloud/api/v1/signin/status", get(status))
                .route("/minimax-cloud/api/v1/signin/claim", post(claim)),
            Site::Modelscope => app
                .route("/openapi/v1/magicubes/transactions", get(status))
                .route("/api/v1/users/login/info", get(claim)),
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
                connection_local_id: Some("cd68f88a-7575-45de-8a9f-d7978a94f271".into()),
                cloud_capable: true,
                updated_at: 0,
                timezone: "Asia/Shanghai".into(),
                zepp_account_id: None,
            });
        }
    }
    let site = Site::Agentrouter;
    for uid in 1..=4 {
        let id = format!("audit-{uid}");
        let input = CredentialInput {
            kind: site.credential().into(),
            subject: id.clone(),
            label: id.clone(),
            origin: site.origin().into(),
            payload: json!({"token":format!("{uid}:mock-{uid}")}),
        };
        credentials::upsert(&pool, &keys, tenant, dev.device_id, "test", &input)
            .await
            .unwrap();
        tasks.push(device::SnapshotTask {
            local_id: id.clone(),
            kind: site.kind().into(),
            name: id,
            executor: "cloud".into(),
            enabled: true,
            schedule: json!({"times":["00:00"]}),
            template_id: None,
            connection_local_id: None,
            cloud_capable: true,
            updated_at: 0,
            timezone: "Asia/Shanghai".into(),
            zepp_account_id: None,
        });
    }
    // 临近日切时不安排跨日复查，第二个账号改为首次即到账。
    let delay_second = (Utc::now() + chrono::Duration::hours(8) + chrono::Duration::minutes(12))
        .date_naive()
        .to_string()
        == crate::daily::today();
    let second_read = Arc::new(std::sync::atomic::AtomicBool::new(false));
    app = app.route("/api/user/self",get(|headers:HeaderMap| async move {
        let uid = headers["new-api-user"].to_str().unwrap().parse::<u64>().unwrap();
        assert_eq!(headers["authorization"],format!("Bearer mock-{uid}"));
        Json(json!({"success":true,"data":{"id":if uid==4 { 1 } else { uid },"quota":uid*500000}}))
    })).route("/api/log/self",get(move |headers:HeaderMap| {
        let second_read = second_read.clone();
        async move {
        let uid = headers["new-api-user"].to_str().unwrap().parse::<u64>().unwrap();
        assert!(uid <= 3);
        let delayed = uid == 2 && delay_second && !second_read.swap(true, std::sync::atomic::Ordering::SeqCst);
        let items = if uid==3 || delayed {vec![]} else {vec![json!({"created_at":Utc::now().timestamp(),"type":4,"user_id":uid,"content":format!("每日签到成功，增加额度 ${uid} 额度")})]};
        Json(json!({"success":true,"data":{"total":items.len(),"items":items}}))
        }
    }));
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    cfg.daily_mock = Some(format!("http://{}", socket.local_addr().unwrap()));
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    device::replace_snapshot(&pool, &dev, &tasks).await.unwrap();
    assert_eq!(tick(&pool, &keys, &cfg).await.unwrap(), 8);
    assert_eq!(tick(&pool, &keys, &cfg).await.unwrap(), 2);
    assert_eq!(tick(&pool, &keys, &cfg).await.unwrap(), 0);
    let pending = recent_jobs(&pool, tenant, 10)
        .await
        .unwrap()
        .into_iter()
        .find(|j| j.task_local_id == "audit-3")
        .unwrap();
    if pending.status == "queued" {
        assert_eq!(pending.attempts, 1);
        assert_eq!(pending.run_at - pending.updated_at, 600);
        assert_eq!(
            device::runs_since(&pool, tenant, dev.device_id, 0, 20)
                .await
                .unwrap()
                .len(),
            // 两个 pending 账号领取后复查仍是可领取：归为「未生效」重排重试，不写运行记录。
            7 - usize::from(delay_second)
        );
        sqlx::query("UPDATE cloud_jobs SET run_at=0 WHERE status='queued' AND task_local_id IN ('audit-2','audit-3')")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            tick(&pool, &keys, &cfg).await.unwrap(),
            1 + usize::from(delay_second)
        );
        assert_eq!(tick(&pool, &keys, &cfg).await.unwrap(), 0);
    } else {
        assert!(!job::can_recheck(
            &pending,
            chrono::DateTime::from_timestamp(pending.updated_at, 0).unwrap()
        ));
    }
    let mut scheduled = pending.clone();
    scheduled.business_day = "2026-12-14".into();
    let before_cutoff = "2026-12-14T15:49:59Z".parse().unwrap();
    assert!(job::can_recheck(&scheduled, before_cutoff));
    assert!(!job::can_recheck(
        &scheduled,
        before_cutoff + chrono::Duration::seconds(1)
    ));
    scheduled.attempts = 2;
    assert!(!job::can_recheck(&scheduled, before_cutoff));
    scheduled.attempts = 1;
    scheduled.trigger = "manual".into();
    assert!(!job::can_recheck(&scheduled, before_cutoff));
    for job in recent_jobs(&pool, tenant, 10).await.unwrap() {
        assert!(!job.detail.contains("mock-"));
        let expected = if job.task_local_id.ends_with("good")
            || matches!(job.task_local_id.as_str(), "audit-1" | "audit-2")
        {
            "done"
        } else if job.task_local_id.ends_with("expired") || job.task_local_id == "audit-4" {
            "needs_auth"
        } else if job.task_local_id.ends_with("pending") {
            // 领取明确没生效（复查仍是可领取）：撤销登记并排 10 分钟后重试，不记「待核实」
            assert_eq!(job.attempts, 1);
            assert_eq!(job.run_at - job.updated_at, 600);
            assert!(job.detail.contains("复查仍为未签到"), "{}", job.detail);
            "queued"
        } else {
            "uncertain"
        };
        assert_eq!(job.status, expected, "{} {}", job.task_local_id, job.detail);
    }
    let rows = device::runs_since(&pool, tenant, dev.device_id, 0, 20)
        .await
        .unwrap();
    assert_eq!(rows.len(), 8);
    for row in rows {
        if matches!(row.task_local_id.as_str(), "audit-1" | "audit-2") {
            let uid = if row.task_local_id == "audit-1" { 1 } else { 2 };
            let v = row.readings.unwrap();
            assert_eq!(v["balance"]["today_usd"], json!(uid as f64));
            assert_eq!(v["balance"]["month_usd"], json!(uid as f64));
            assert_eq!(v["balance"]["ledger_usd"], json!(uid as f64));
            let text = balance_text(Some(&v.to_string())).unwrap();
            assert!(text.contains("本月签到 USD") && text.contains("可查流水累计 USD"));
            assert!(text.contains(&format!("本月签到 USD {uid}.00")), "{text}");
            assert!(
                text.contains(&format!("可查流水累计 USD {uid}.00")),
                "{text}"
            );
            assert_eq!(v["balance"]["after"]["quota"], uid * 500000);
            assert_eq!(v["claimed"], false);
            assert_eq!(v["account"], row.task_local_id);
            assert!(!v.to_string().contains("mock-"));
        } else if row.task_local_id == "audit-3" {
            let v = row.readings.unwrap();
            assert_eq!(v["balance"]["after"]["quota"], 1500000);
            assert!(v["balance"]["today_usd"].is_null());
            assert_eq!(v["claimed"], false);
            assert!(
                balance_text(Some(&v.to_string()))
                    .unwrap()
                    .starts_with("剩余 USD 3.00")
            );
        } else if row.task_local_id.ends_with("good") {
            let values = row.readings.unwrap();
            assert_eq!(values["binding_id"], "cd68f88a-7575-45de-8a9f-d7978a94f271");
            let expected = if row.task_local_id.starts_with("workbuddy") {
                json!({"amount":10,"unit":"积分"})
            } else {
                json!({"amount":300.5,"unit":"额度"})
            };
            assert_eq!(values["balance"]["reward"], expected);
            if row.task_local_id.starts_with("workbuddy") {
                assert_eq!(values["balance"]["credits"]["remaining"], json!(150.5));
                assert!(values["balance"]["credits"]["at"].is_string());
                assert!(
                    balance_text(Some(&values.to_string()))
                        .unwrap()
                        .contains("剩余 150.5 积分")
                );
            }
            assert!(!values.to_string().contains("mock-"));
        } else {
            assert!(row.readings.is_none());
        }
    }
    assert_eq!(writes.lock().unwrap().len(), 4);
    sqlx::query("DELETE FROM cloud_jobs")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(tick(&pool, &keys, &cfg).await.unwrap(), 8);
    assert_eq!(tick(&pool, &keys, &cfg).await.unwrap(), 2);
    // 两个 pending 账号上次已撤销登记，重新触发会再领一次（共 4 + 2 次领取请求）
    assert_eq!(writes.lock().unwrap().len(), 6);
}

#[tokio::test]
async fn agentrouter_claim_handoff_and_readback() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut cfg = crate::config::for_tests(dir.path().join("db"), dir.path().join("key"));
    let pool = crate::db::connect(&cfg.db).await?;
    let tenant = auth::create_tenant(&pool, "agent@example.org", "password-123", false).await?;
    let keys = Keyring::new([5; 32]);
    let dev = device::register(&pool, tenant, "pc").await?.auth;
    let site = Site::AgentrouterClaim;
    let writes = Arc::new(Mutex::new(Vec::<String>::new()));
    let submitted = writes.clone();
    let seen = writes.clone();
    let app=Router::new()
        .route("/api/user/self",get(|headers:HeaderMap|async move {
            let id=headers["new-api-user"].to_str().unwrap().parse::<u64>().unwrap();
            Json(json!({"success":true,"data":{"id":if id==4 {1} else {id},"email":format!("{id}@test"),"quota":500000}}))
        }))
        .route("/api/log/self",get(move |headers:HeaderMap|async move {
            let id=headers["new-api-user"].to_str().unwrap().parse::<u64>().unwrap();
            let paid=id==2 || (id==1 && seen.lock().unwrap().contains(&"1@test".to_string()));
            let rows=if paid {vec![json!({"type":4,"user_id":id,"created_at":Utc::now().timestamp(),"content":"每日签到成功，增加额度 $25 额度"})]} else {vec![]};
            Json(json!({"success":true,"data":{"total":rows.len(),"items":rows}}))
        }))
        .route("/api/user/login",post(move |headers:HeaderMap,Json(body):Json<Value>|async move {
            assert!(!headers.contains_key("authorization"));
            assert_eq!(body["password"]," test-password ");
            let login=body["username"].as_str().unwrap();
            submitted.lock().unwrap().push(login.into());
            let id=login.split_once('@').unwrap().0.parse::<u64>().unwrap();
            Json(json!({"success":id!=5,"data":{"id":id,"checked_in":true}}))
        }));
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    cfg.daily_mock = Some(format!("http://{}", socket.local_addr()?));
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    let mut tasks = Vec::new();
    for id in 1..=7 {
        let subject = format!("claim-{id}");
        let mut input = CredentialInput {
            kind: site.credential().into(),
            subject: subject.clone(),
            label: subject.clone(),
            origin: site.origin().into(),
            payload: json!({"token":format!("{id}:test-access"),"password":" test-password "}),
        };
        credentials::upsert(&pool, &keys, tenant, dev.device_id, "pc", &input).await?;
        input.kind = Site::Agentrouter.credential().into();
        assert!(credentials::validate(&input).is_err());
        tasks.push(serde_json::from_value::<device::SnapshotTask>(json!({"local_id":subject,"name":subject,"kind":site.kind(),"executor":"cloud","cloud_capable":true,"schedule":{"times":["00:00"]}}))?);
    }
    credentials::revoke(
        &pool,
        tenant,
        Some(dev.device_id),
        "pc",
        site.credential(),
        "claim-7",
    )
    .await?;
    let up = serde_json::from_value(
        json!({"claim-6":{"id":"up","version":1,"cloud":true,"pending":true,"last":{"date":"","slot":""},"claim_day":crate::daily::today()}}),
    )?;
    device::snapshot_with_handoffs(&pool, &dev, &tasks, up).await?;
    assert_eq!(tick(&pool, &keys, &cfg).await?, 7);
    // 模拟服务重启和到期复查，登录无流水的账号不能再次提交。
    pool.close().await;
    let pool = crate::db::connect(&cfg.db).await?;
    sqlx::query("UPDATE cloud_jobs SET run_at=0 WHERE status='queued'")
        .execute(&pool)
        .await?;
    tick(&pool, &keys, &cfg).await?;
    let rows = device::runs_since(&pool, tenant, dev.device_id, 0, 20).await?;
    assert_eq!(rows.len(), 7);
    for row in rows {
        let expected = match row.task_local_id.as_str() {
            "claim-1" => "checked-in",
            "claim-2" => "already-checked-in",
            "claim-3" | "claim-6" => "uncertain",
            _ => "needs-auth",
        };
        assert_eq!(row.outcome, expected, "{}", row.task_local_id);
        if expected == "needs-auth" {
            assert!(row.readings.is_none());
        }
        if expected == "checked-in" {
            let readings = row.readings.unwrap();
            assert_eq!(readings["balance"]["today_usd"], 25.0);
            assert_eq!(readings["claimed"], true);
            assert!(!readings.to_string().contains("test-"));
        }
    }
    let other = device::register(&pool, tenant, "pc2").await?.auth;
    let mut duplicate = tasks[2].clone();
    duplicate.local_id = "another".into();
    credentials::upsert(
        &pool,
        &keys,
        tenant,
        other.device_id,
        "pc2",
        &CredentialInput {
            kind: site.credential().into(),
            subject: duplicate.local_id.clone(),
            label: "other".into(),
            origin: site.origin().into(),
            payload: json!({"token":"3:rotated","password":" test-password "}),
        },
    )
    .await?;
    device::replace_snapshot(&pool, &other, &[duplicate]).await?;
    tick(&pool, &keys, &cfg).await?;
    let mut actual = writes.lock().unwrap().clone();
    actual.sort();
    assert_eq!(actual, ["1@test", "3@test", "5@test"]);
    tasks[2].executor = "local".into();
    let back = serde_json::from_value(
        json!({"claim-3":{"id":"back","version":1,"cloud":false,"pending":true,"last":{"date":"","slot":""}},"claim-6":{"id":"up","version":1,"cloud":true,"pending":false,"last":{"date":"","slot":""}}}),
    )?;
    let ack = device::snapshot_with_handoffs(&pool, &dev, &tasks, back).await?;
    assert_eq!(json!(ack)["claim-3"]["claim_day"], crate::daily::today());
    Ok(())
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
        zepp_account_id: None,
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

/// 已下线站点（简直了）的任务与在途作业：已进队列的旧作业不能落入刷步分支，
/// 必须以「任务类型已下线」失败收尾，且不发任何站点请求。
#[tokio::test]
async fn retired_kind_job_fails_instead_of_running_as_zepp() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = crate::config::for_tests(dir.path().join("db"), dir.path().join("key"));
    let pool = crate::db::connect(&cfg.db).await.unwrap();
    let tenant = auth::create_tenant(&pool, "retired@example.org", "password-123", false)
        .await
        .unwrap();
    let keys = Keyring::new([5; 32]);
    let code = device::new_pairing_code(&pool, tenant).await.unwrap();
    let dev = device::pair(&pool, &code, "测试机")
        .await
        .unwrap()
        .unwrap()
        .auth;
    let now = Utc::now().timestamp();
    sqlx::query(
        "INSERT INTO tasks (tenant_id, device_id, local_id, kind, name, schedule_json, executor, enabled, created_at, updated_at) \
         VALUES (?, ?, 'old-jz', 'jianzhile-checkin', '简直了', '{\"times\":[\"09:00\"]}', 'cloud', 1, ?, ?)",
    )
    .bind(tenant.0)
    .bind(dev.device_id)
    .bind(now)
    .bind(now)
    .execute(&pool)
    .await
    .unwrap();
    let today = today_in("Asia/Shanghai");
    sqlx::query(
        "INSERT INTO cloud_jobs (id, tenant_id, device_id, task_local_id, kind, business_day, slot, status, run_at, updated_at, attempts) \
         VALUES ('job-old-jz', ?, ?, 'old-jz', 'jianzhile-checkin', ?, 540, 'running', ?, ?, 1)",
    )
    .bind(tenant.0)
    .bind(dev.device_id)
    .bind(&today)
    .bind(now)
    .bind(now)
    .execute(&pool)
    .await
    .unwrap();
    let job = Job {
        tenant_id: tenant.0,
        device_id: Some(dev.device_id),
        id: "job-old-jz".into(),
        task_local_id: "old-jz".into(),
        kind: "jianzhile-checkin".into(),
        business_day: today.clone(),
        status: "running".into(),
        attempts: 1,
        run_at: now,
        trigger: "queued".into(),
        detail: String::new(),
        updated_at: now,
    };
    let verdict = job::run_task(&pool, &keys, &cfg, &job).await.unwrap();
    match verdict {
        Verdict::Failed { detail } => assert!(detail.contains("已下线"), "{detail}"),
        other => panic!("已下线任务应判失败，实际: {other:?}"),
    }
    // 也不应写运行记录 —— 作业只是认领了但没执行。
    let runs: i64 = sqlx::query_scalar("SELECT count(*) FROM runs")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(runs, 0);
}
