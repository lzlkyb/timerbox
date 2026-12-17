//! 云端执行：New API 签到、Zepp 刷步（mock 上游见 common）。

mod common;
use common::*;

// ---------- New API 签到 ----------

#[tokio::test]
async fn newapi_checks_in_once_and_never_resubmits() {
    let (t, shared) = newapi_ready().await;
    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    assert_eq!(run_outcomes(&t).await, ["checked-in"]);
    assert_eq!(job(&t, "site-checkin-1").await.0, "done");
    assert_eq!(claim_state(&t).await.as_deref(), Some("done"));
    assert!(shared.lock().unwrap().posts == 1);
    let results = device::runs_since(&t.pool, t.tenant, device_id_of(&t).await, 0, 20)
        .await
        .unwrap();
    let values = results[0].readings.as_ref().unwrap();
    assert_eq!(values["balance"]["reward"]["amount"], 42);
    assert_eq!(values["balance"]["before"]["quota"], 1_000_000);
    let detail = executor::balance_text(Some(&values.to_string())).unwrap();
    assert!(
        detail.contains("获得 42 额度") && detail.contains("余额净增 0 额度"),
        "实际：{detail}"
    );

    // 同一天再来一个作业：账本说已经完成，直接判「已签过」，不再发 POST
    drop_job(&t, "site-checkin-1").await;
    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    assert_eq!(run_outcomes(&t).await, ["checked-in", "already-checked-in"]);
    assert!(shared.lock().unwrap().posts == 1, "同一天不应该再提交");
}

#[tokio::test]
async fn unknown_status_blocks_submit_and_delayed_status_does_not_resubmit() {
    let (t, shared) = newapi_ready().await;
    shared.lock().unwrap().post_mode = "missing_status".into();
    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    assert_eq!(shared.lock().unwrap().posts, 0);
    assert_eq!(claim_state(&t).await, None);
    shared.lock().unwrap().post_mode = "delayed".into();
    for _ in 0..2 {
        drop_job(&t, "site-checkin-1").await;
        executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
        assert_eq!(job(&t, "site-checkin-1").await.0, "uncertain");
        assert_eq!(shared.lock().unwrap().posts, 1);
    }
}

#[tokio::test]
async fn already_checked_in_skips_the_submit() {
    let (t, shared) = newapi_ready().await;
    shared.lock().unwrap().checked_in = true;
    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    assert_eq!(run_outcomes(&t).await, ["already-checked-in"]);
    assert_eq!(shared.lock().unwrap().posts, 0);
}

#[tokio::test]
async fn rate_limit_backs_off_and_releases_the_claim() {
    let (t, shared) = newapi_ready().await;
    shared.lock().unwrap().post_mode = "rate".into();
    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    let (status, detail) = job(&t, "site-checkin-1").await;
    assert_eq!(status, "queued");
    assert!(detail.contains("限流"), "实际：{detail}");
    // 限流发生在提交之前：不写运行记录、不占账本，退避后可以再来
    assert!(run_outcomes(&t).await.is_empty());
    assert_eq!(claim_state(&t).await, None);
    let run_at: i64 = sqlx::query_scalar(
        "SELECT run_at FROM cloud_jobs WHERE tenant_id = ? AND status = 'queued'",
    )
    .bind(t.tenant.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert!(run_at > chrono::Utc::now().timestamp() + 30);
}

#[tokio::test]
async fn lost_receipt_is_rechecked_and_never_resent() {
    let (t, shared) = newapi_ready().await;
    shared.lock().unwrap().post_mode = "err500".into();
    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    assert_eq!(run_outcomes(&t).await, ["uncertain"]);
    assert_eq!(job(&t, "site-checkin-1").await.0, "uncertain");
    assert_eq!(claim_state(&t).await.as_deref(), Some("uncertain"));

    // 再跑一次：只回查，不重发；站点仍说没签 → 继续标「待核实」
    drop_job(&t, "site-checkin-1").await;
    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    assert_eq!(shared.lock().unwrap().posts, 1, "结果不明时绝不能重复提交");
    assert_eq!(run_outcomes(&t).await, ["uncertain", "uncertain"]);

    // 站点后来显示已签：回查确认，账本落定
    shared.lock().unwrap().checked_in = true;
    drop_job(&t, "site-checkin-1").await;
    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    assert_eq!(run_outcomes(&t).await.len(), 3);
    assert_eq!(claim_state(&t).await.as_deref(), Some("done"));
    assert_eq!(shared.lock().unwrap().posts, 1);
}

#[tokio::test]
async fn expired_auth_pauses_for_reauthorization() {
    let (t, shared) = newapi_ready().await;
    shared.lock().unwrap().status_code = 401;
    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    assert_eq!(job(&t, "site-checkin-1").await.0, "needs_auth");
    assert_eq!(run_outcomes(&t).await, ["needs-auth"]);
    assert_eq!(claim_state(&t).await, None, "没提交就不该占账本");
}

#[tokio::test]
async fn missing_credential_needs_auth() {
    let t = setup().await;
    cloud_device(&t, "site-checkin", Some("conn-1")).await;
    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    assert_eq!(job(&t, "site-checkin-1").await.0, "needs_auth");
}

#[tokio::test]
async fn paused_site_fails_without_touching_the_site() {
    let (t, shared) = newapi_ready().await;
    sqlx::query(
        "INSERT INTO site_limits (site, daily_cap, status) VALUES ('127.0.0.1', 200, 'paused')",
    )
    .execute(&t.pool)
    .await
    .unwrap();
    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    let (status, detail) = job(&t, "site-checkin-1").await;
    assert_eq!(status, "failed");
    assert!(detail.contains("暂停"), "实际：{detail}");
    assert_eq!(shared.lock().unwrap().gets, 0);
}

// ---------- Zepp 刷步 ----------

#[tokio::test]
async fn zepp_writes_steps_and_reads_back() {
    let (t, shared) = zepp_ready().await;
    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    assert_eq!(
        job(&t, "zepp-step-1").await.0,
        "done",
        "{:?}",
        job(&t, "zepp-step-1").await
    );
    let detail: String = sqlx::query_scalar("SELECT detail FROM runs WHERE tenant_id = ?")
        .bind(t.tenant.0)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert!(detail.contains("回读校验通过"), "实际：{detail}");
    let results = device::runs_since(&t.pool, t.tenant, device_id_of(&t).await, 0, 20)
        .await
        .unwrap();
    let values = results[0].readings.as_ref().unwrap();
    assert_eq!(values["reading"]["before"], 0);
    assert_eq!(values["steps"], values["step"]);
    let steps = shared.lock().unwrap().steps.unwrap_or(0);
    assert!((2500..=6000).contains(&steps), "步数 {steps} 不在预期区间");
}

#[tokio::test]
async fn zepp_unbound_account_auto_binds_a_virtual_device() {
    // 从未绑定过设备的账号：华米会拦截第三方同步。软件自动绑一个虚拟测试设备，
    // 再用它的真实 ID 提交 —— 用户不需要再去第三方网站。
    let (t, shared) = zepp_ready().await;
    shared.lock().unwrap().no_device = true;
    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    let (status, detail) = job(&t, "zepp-step-1").await;
    assert_eq!(status, "done", "{detail}");
    assert!(detail.contains("自动绑定测试设备"), "实际：{detail}");
    assert_eq!(shared.lock().unwrap().binds, 1, "只应绑定一次");

    // 再跑一次（次日）：已有设备，不应重复绑定
    drop_job(&t, "zepp-step-1").await;
    shared.lock().unwrap().no_device = false;
    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    assert_eq!(job(&t, "zepp-step-1").await.0, "done");
    assert_eq!(shared.lock().unwrap().binds, 1, "已有设备时不应再绑定");
}

#[tokio::test]
async fn zepp_auto_bind_off_fails_instead_of_using_a_fake_device() {
    let mut t = setup().await;
    let shared: Shared = Arc::new(Mutex::new(Mock::default()));
    shared.lock().unwrap().no_device = true;
    let origin = spawn(upstream(shared.clone())).await;
    t.cfg.zepp = ZeppEndpoints {
        api_user: origin.clone(),
        account: origin.clone(),
        mifit: origin,
    };
    let dev = cloud_device(&t, "zepp-step", None).await;
    credentials::upsert(
        &t.pool,
        &t.keys,
        t.tenant,
        dev.device_id,
        "测试机",
        &credentials::CredentialInput {
            kind: credentials::KIND_ZEPP.into(),
            subject: executor::ZEPP_SUBJECT.into(),
            label: "zepp@example.com".into(),
            origin: String::new(),
            payload: json!({
                "username": "zepp@example.com",
                "password": "pw",
                "min_step": 5000,
                "max_step": 6000,
                "verify": true,
                "auto_bind": false
            }),
        },
    )
    .await
    .unwrap();
    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    let (status, detail) = job(&t, "zepp-step-1").await;
    assert_eq!(status, "failed", "{detail}");
    assert!(detail.contains("未绑定任何设备"), "实际：{detail}");
    let g = shared.lock().unwrap();
    assert_eq!(g.binds, 0, "关闭后不应绑定");
    assert_eq!(g.steps, None, "也不能用假设备 ID 提交");
}

#[tokio::test]
async fn zepp_missing_auto_bind_defaults_to_on_for_old_clients() {
    // 旧桌面端上传的凭据没有 auto_bind：按开启处理，新账号才不用回第三方网站
    let (t, shared) = zepp_ready().await;
    shared.lock().unwrap().no_device = true;
    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    assert_eq!(job(&t, "zepp-step-1").await.0, "done");
    assert_eq!(shared.lock().unwrap().binds, 1);
}

#[tokio::test]
async fn zepp_refuses_the_fake_device_id() {
    let (t, shared) = zepp_ready().await;
    shared.lock().unwrap().fake_device = true;
    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    let (status, detail) = job(&t, "zepp-step-1").await;
    assert_eq!(status, "failed");
    assert!(detail.contains("假设备"), "实际：{detail}");
    assert_eq!(shared.lock().unwrap().steps, None, "假设备 ID 不应该被提交");
}

#[tokio::test]
async fn zepp_tasks_use_the_account_they_bind() {
    let mut t = setup().await;
    let shared: Shared = Arc::new(Mutex::new(Mock::default()));
    let origin = spawn(upstream(shared.clone())).await;
    t.cfg.zepp = ZeppEndpoints {
        api_user: origin.clone(),
        account: origin.clone(),
        mifit: origin,
    };
    let dev = cloud_device(&t, "zepp-step", None).await;
    let mut first = snapshot_task("zepp-step", None);
    first.local_id = "zepp-a".into();
    first.name = "账号 A".into();
    first.zepp_account_id = Some("acc-a".into());
    let mut second = snapshot_task("zepp-step", None);
    second.local_id = "zepp-b".into();
    second.name = "账号 B".into();
    second.zepp_account_id = Some("acc-b".into());
    device::replace_snapshot(&t.pool, &dev, &[first, second])
        .await
        .unwrap();
    for (subject, user, step) in [
        ("acc-a", "a@example.com", 3000),
        ("acc-b", "b@example.com", 9000),
    ] {
        credentials::upsert(
            &t.pool,
            &t.keys,
            t.tenant,
            dev.device_id,
            "测试机",
            &credentials::CredentialInput {
                kind: credentials::KIND_ZEPP.into(),
                subject: subject.into(),
                label: user.into(),
                origin: String::new(),
                payload: json!({
                    "username": user,
                    "password": "pw",
                    "min_step": step,
                    "max_step": step,
                    "verify": true
                }),
            },
        )
        .await
        .unwrap();
    }
    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT task_local_id, account, outcome FROM runs WHERE tenant_id = ? ORDER BY task_local_id",
    )
    .bind(t.tenant.0)
    .fetch_all(&t.pool)
    .await
    .unwrap();
    assert_eq!(
        rows,
        vec![
            (
                "zepp-a".to_string(),
                "a@example.com".to_string(),
                "checked-in".to_string()
            ),
            (
                "zepp-b".to_string(),
                "b@example.com".to_string(),
                "checked-in".to_string()
            ),
        ]
    );
}
