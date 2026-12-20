//! 设备吊销：凭据与镜像任务一并清掉，之后的请求立刻被拒。

mod device_common;
use device_common::*;

/// 吊销设备不只是让令牌失效：任务镜像随外键清掉，排着没跑的作业作废，
/// 这台设备专用的凭据删掉密文；别的设备还有任务在用的凭据留着。
#[tokio::test]
async fn revoking_a_device_clears_its_mirror_jobs_and_credentials() {
    let t = setup().await;
    let (a, token_a) = pair(&t, "A 的电脑").await;
    let (_, token_b) = pair(&t, "B 的电脑").await;
    let device_a = a["device_id"].as_i64().unwrap();

    // A 把站点签到和刷步都托付给了云端；B 只托付了刷步
    let res = send_device(
        &t,
        &token_a,
        snapshot(json!([
            cloud_task("a-site", "site-checkin", Some("conn-1")),
            cloud_task("a-zepp", "zepp-step", None),
            task("留在本机的", 100),
        ])),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK, "{}", body_json(res).await);
    let res = send_device(
        &t,
        &token_b,
        snapshot(json!([cloud_task("b-zepp", "zepp-step", None)])),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK, "{}", body_json(res).await);
    upload_credential(&t, &token_a, credentials::KIND_NEWAPI, "conn-1").await;
    upload_credential(
        &t,
        &token_a,
        credentials::KIND_ZEPP,
        credentials::ZEPP_SUBJECT,
    )
    .await;

    // A 的站点任务有一条排着还没执行的作业
    sqlx::query(
        "INSERT INTO cloud_jobs (id, tenant_id, device_id, task_local_id, kind, business_day, \
         status, attempts, run_at, trigger, detail, updated_at) \
         VALUES ('job-a-site', ?, ?, 'a-site', 'site-checkin', '2026-12-12', 'queued', 0, 1, \
         'schedule', '', 1)",
    )
    .bind(t.tenant.0)
    .bind(device_a)
    .execute(&t.pool)
    .await
    .unwrap();

    assert!(
        device::revoke(&t.pool, t.tenant, device_a, "a@example.com")
            .await
            .unwrap()
    );

    // 镜像：A 的三个任务（连同留在本机跑的那个）都没了，B 的还在
    let mine: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM tasks WHERE tenant_id = ? AND device_id = ?")
            .bind(t.tenant.0)
            .bind(device_a)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(mine.0, 0);
    let left: Vec<(String,)> = sqlx::query_as("SELECT local_id FROM tasks WHERE tenant_id = ?")
        .bind(t.tenant.0)
        .fetch_all(&t.pool)
        .await
        .unwrap();
    assert_eq!(left, vec![("b-zepp".to_string(),)]);

    let jobs: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM cloud_jobs WHERE tenant_id = ? AND task_local_id = 'a-site'",
    )
    .bind(t.tenant.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(jobs.0, 0, "排着没跑的作业要作废");

    // 凭据是设备私有的（两台电脑各传各的），随设备一起删。
    // 别的设备要用，得自己再传一份 —— 共用一份就成了「用着别人的账号」。
    let keys: Vec<(String, String)> = credentials::list(&t.pool, t.tenant)
        .await
        .unwrap()
        .into_iter()
        .map(|c| (c.kind, c.subject))
        .collect();
    assert!(keys.is_empty(), "A 传上去的凭据要跟着 A 走：{keys:?}");

    // 审计里说得清撤了哪份
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT action, detail FROM audit WHERE tenant_id = ? ORDER BY id")
            .bind(t.tenant.0)
            .fetch_all(&t.pool)
            .await
            .unwrap();
    assert!(rows.contains(&(
        "credential.revoke".to_string(),
        "New API 令牌 conn-1".to_string()
    )));
    assert!(rows.iter().any(|(action, detail)| {
        action == "device.revoke" && detail.contains("A 的电脑") && detail.contains("2 条")
    }));

    // 已经吊销的设备再吊一次不算成功
    assert!(
        !device::revoke(&t.pool, t.tenant, device_a, "a@example.com")
            .await
            .unwrap()
    );
    // 别的租户吊不了别人的设备
    let (b, _) = pair(&t, "B 的第二台").await;
    let device_b = b["device_id"].as_i64().unwrap();
    let other = auth::create_tenant(&t.pool, "c@example.com", "password-123", false)
        .await
        .unwrap();
    assert!(
        !device::revoke(&t.pool, other, device_b, "c@example.com")
            .await
            .unwrap()
    );
    assert!(
        device::authenticate(&t.pool, &token_b)
            .await
            .unwrap()
            .is_some(),
        "别的租户吊不掉这台设备"
    );
}

async fn run_page(t: &TestApp, token: &str, since: i64, limit: i64) -> Vec<i64> {
    let res = send_device(
        t,
        token,
        Request::builder()
            .uri(format!("/api/device/runs?since={since}&limit={limit}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    body_json(res)
        .await
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["created_at"].as_i64().unwrap())
        .collect()
}

/// 结果从旧到新给，条数上限内先给旧的：一次拿不完的，把游标挪到这批最后一条接着取，
/// 离线期间攒下的就能一批批补齐，中间那段不会跳过去。
#[tokio::test]
async fn device_runs_are_oldest_first_so_a_backlog_can_be_paged_through() {
    let t = setup().await;
    let (dev, token) = pair(&t, "A 的电脑").await;
    let device_id = dev["device_id"].as_i64().unwrap();
    for (id, at) in [("run-1", 10), ("run-2", 20), ("run-3", 30)] {
        sqlx::query(
            "INSERT INTO runs (id, tenant_id, device_id, task_local_id, business_day, outcome, \
             detail, trigger, elapsed_ms, created_at) \
             VALUES (?, ?, ?, 'task-1', '2026-12-12', 'checked-in', '', 'schedule', 1, ?)",
        )
        .bind(id)
        .bind(t.tenant.0)
        .bind(device_id)
        .bind(at)
        .execute(&t.pool)
        .await
        .unwrap();
    }

    assert_eq!(run_page(&t, &token, 0, 2).await, [10, 20]);
    assert_eq!(run_page(&t, &token, 20, 2).await, [30]);
}

/// 没带令牌、令牌伪造都拒。
#[tokio::test]
async fn device_api_requires_a_valid_bearer() {
    let t = setup().await;
    let res = send(
        &t.app,
        Request::builder()
            .uri("/api/device/runs")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let res = send_device(
        &t,
        "not-a-real-token",
        Request::builder()
            .uri("/api/device/runs")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn meta_reports_invite_registration() {
    let t = setup().await;
    let res = send(
        &t.app,
        Request::builder()
            .uri("/api/meta")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_json(res).await;
    assert_eq!(body["api_version"], json!(1));
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(body["revision"], timerbox_cloud::version::REVISION);
    assert_eq!(body["built_at"], timerbox_cloud::version::BUILT_AT);
    assert_eq!(body["agentrouter_claim"], true);
    assert_eq!(body["minimax"], true);
    assert_eq!(body["modelscope"], true);
    assert!(body.get("migrations").is_none());
    // 没配上游密钥就不宣告模型服务，桌面端据此继续用本地规则
    assert!(body.get("ai").is_none());
    assert_eq!(body["snapshot_schema"], json!(4));
    assert_eq!(body["registration"], json!("invite"));
    assert_eq!(body["service"], json!("timerbox-cloud"));
}
