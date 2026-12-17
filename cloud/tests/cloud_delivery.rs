//! 通知投递、注册与账号删除。

mod common;
use common::*;

// ---------- 通知 ----------

#[tokio::test]
async fn webhook_receives_alerts_but_not_unwanted_success_notes() {
    let t = setup().await;
    let received: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let rx = received.clone();
    let hook = Router::new()
        .route(
            "/hook",
            post(move |Json(v): Json<Value>| {
                let rx = rx.clone();
                async move {
                    rx.lock().unwrap().push(v);
                    "ok"
                }
            }),
        )
        .with_state(());
    let hook_url = format!("{}/hook", spawn(hook).await);
    notify::upsert(
        &t.pool,
        &t.keys,
        t.tenant,
        "a@example.com",
        notify::KIND_WEBHOOK,
        &notify::ChannelConfig {
            url: hook_url,
            format: "wecom".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap();

    let day = "2026-12-12";
    let job = executor::Job {
        tenant_id: t.tenant.0,
        // 这个用例只验通知投递，不执行任务，所以作业不需要设备归属
        device_id: None,
        id: "j1".into(),
        task_local_id: "site-checkin-1".into(),
        kind: "site-checkin".into(),
        business_day: day.into(),
        status: "done".into(),
        attempts: 1,
        run_at: 0,
        trigger: "schedule".into(),
        detail: String::new(),
        updated_at: 0,
    };
    // 成功类：没勾「成功也通知」，不投递
    timerbox_cloud::events::after_run(&t.pool, &t.keys, &job, "checked-in", "").await;
    notify::deliver_pending(&t.pool, &t.keys, &t.cfg)
        .await
        .unwrap();
    assert!(received.lock().unwrap().is_empty());

    // 需要重新授权：告警，投递；同一件事同一天只发一条。原因要进正文 ——
    // 只写「凭据失效」的话，用户得自己去翻执行日志才知道是哪一种
    for _ in 0..3 {
        timerbox_cloud::events::after_run(
            &t.pool,
            &t.keys,
            &job,
            "needs-auth",
            "凭据未上传或已撤销，请在桌面端重新开启云端执行",
        )
        .await;
    }
    notify::deliver_pending(&t.pool, &t.keys, &t.cfg)
        .await
        .unwrap();
    let got = received.lock().unwrap().clone();
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0]["msgtype"], "text");
    let content = got[0]["text"]["content"].as_str().unwrap();
    assert!(content.contains("需要重新授权"), "{content}");
    assert!(content.contains("凭据未上传或已撤销"), "{content}");

    let failed: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM notifications WHERE status = 'sent'")
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(failed, 1);
}

#[tokio::test]
async fn quiet_hours_hold_notifications_until_they_end() {
    let t = setup().await;
    let now = chrono::Utc::now().with_timezone(&chrono_tz::Asia::Shanghai);
    let s = now - chrono::Duration::hours(1);
    let e = now + chrono::Duration::hours(1);
    let start = format!("{:02}:{:02}", s.hour(), s.minute());
    let end_hour = format!("{:02}:{:02}", e.hour(), e.minute());
    notify::upsert(
        &t.pool,
        &t.keys,
        t.tenant,
        "a@example.com",
        notify::KIND_WEBHOOK,
        &notify::ChannelConfig {
            url: "https://example.com/hook".into(),
            quiet_start: start,
            quiet_end: end_hour,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    notify::enqueue(&t.pool, &t.keys, t.tenant, "alert", "k", "标题", "内容")
        .await
        .unwrap();
    // 没有能投的渠道也不会立刻发：免打扰把 next_at 推后了
    let next_at: i64 = sqlx::query_scalar("SELECT next_at FROM notifications")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert!(
        next_at > chrono::Utc::now().timestamp() + 3000,
        "免打扰应该推迟投递"
    );
    notify::deliver_pending(&t.pool, &t.keys, &t.cfg)
        .await
        .unwrap();
    let queued: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM notifications WHERE status = 'queued'")
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(queued, 1, "免打扰时段内不应投递");
}

// ---------- 注册与账号 ----------

#[tokio::test]
async fn registration_is_gated_and_needs_a_verified_code() {
    let t = setup().await;
    // 默认邀请制：注册页直接提示没开放
    let res = send(
        &t.app,
        Request::builder()
            .uri("/register")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert!(body_text(res).await.contains("没有开放注册"));

    settings::set(&t.pool, settings::REGISTRATION, "open")
        .await
        .unwrap();
    let res = send(
        &t.app,
        Request::builder()
            .uri("/register")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let csrf = cookie_value(&res, "tb_csrf").unwrap();
    assert!(res.status().is_success());

    // 开放注册时登录页同时给出开放注册与邀请链接两个入口
    let login_html = body_text(
        send(
            &t.app,
            Request::builder()
                .uri("/login")
                .body(Body::empty())
                .unwrap(),
        )
        .await,
    )
    .await;
    assert!(login_html.contains("/register"), "{login_html}");
    assert!(
        login_html.contains("/join"),
        "开放注册时也应提示邀请入口: {login_html}"
    );

    // 没有验证码：拒绝，且不建租户
    let res = send(
        &t.app,
        web_form(
            "",
            &csrf,
            "/register",
            format!(
                "email=new@example.com&password=password-123&password_confirm=password-123&code=000000&terms=on&_csrf={csrf}"
            ),
        ),
    )
    .await;
    assert!(body_text(res).await.contains("请先获取邮箱验证码"));

    // 写入一枚验证码的哈希（等价于「邮件已送达并输入正确」）
    sqlx::query(
        "INSERT INTO email_codes (email, code_hash, expires_at, created_at, attempts) \
         VALUES ('new@example.com', ?, ?, ?, 0)",
    )
    .bind(auth::token_hash("135790"))
    .bind(chrono::Utc::now().timestamp() + 600)
    .bind(chrono::Utc::now().timestamp())
    .execute(&t.pool)
    .await
    .unwrap();
    let res = send(
        &t.app,
        web_form(
            "",
            &csrf,
            "/register",
            format!(
                "email=new@example.com&password=password-123&password_confirm=password-123&code=135790&terms=on&_csrf={csrf}"
            ),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    let (plan,): (String,) =
        sqlx::query_as("SELECT plan FROM tenants WHERE email = 'new@example.com'")
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(plan, "free");
    // 开放注册的账号在管理端应派生为「开放注册」来源（走真实列表查询，不抄 SQL 表达式）
    let tenants = timerbox_cloud::repo::admin_list_tenants(&t.pool)
        .await
        .unwrap();
    let new_user = tenants
        .iter()
        .find(|row| row.email == "new@example.com")
        .expect("自助注册的账号应出现在管理列表");
    assert_eq!(new_user.source, "open");
    // 验证码用掉即删
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM email_codes")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn registration_rejects_mismatched_password_confirmation() {
    let t = setup().await;
    settings::set(&t.pool, settings::REGISTRATION, "open")
        .await
        .unwrap();
    let res = send(
        &t.app,
        Request::builder()
            .uri("/register")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let csrf = cookie_value(&res, "tb_csrf").unwrap();
    assert!(
        body_text(res).await.contains("name=\"password_confirm\""),
        "注册页必须提供确认密码输入框，否则用户永远过不了服务端校验"
    );

    sqlx::query(
        "INSERT INTO email_codes (email, code_hash, expires_at, created_at, attempts) \
         VALUES ('confirm@example.com', ?, ?, ?, 0)",
    )
    .bind(auth::token_hash("246810"))
    .bind(chrono::Utc::now().timestamp() + 600)
    .bind(chrono::Utc::now().timestamp())
    .execute(&t.pool)
    .await
    .unwrap();

    let res = send(
        &t.app,
        web_form(
            "",
            &csrf,
            "/register",
            format!(
                "email=confirm@example.com&password=password-123&password_confirm=password-456&code=246810&terms=on&_csrf={csrf}"
            ),
        ),
    )
    .await;
    let body = body_text(res).await;
    assert!(
        body.contains("两次输入的密码不一致"),
        "两次密码不同必须当场拦下: {body}"
    );
    let exists: Option<(i64,)> =
        sqlx::query_as("SELECT id FROM tenants WHERE email = 'confirm@example.com'")
            .fetch_optional(&t.pool)
            .await
            .unwrap();
    assert!(exists.is_none(), "密码不一致时不应建租户");
    let left: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM email_codes WHERE email = 'confirm@example.com'")
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(left, 1, "验证码没用掉，用户应还能重试");
}

#[tokio::test]
async fn join_rejects_mismatched_password_confirmation() {
    let t = setup().await;
    let code = auth::create_invite(&t.pool, t.tenant, 7).await.unwrap();
    let res = send(
        &t.app,
        Request::builder().uri("/join").body(Body::empty()).unwrap(),
    )
    .await;
    let csrf = cookie_value(&res, "tb_csrf").unwrap();
    assert!(
        body_text(res).await.contains("name=\"password_confirm\""),
        "邀请注册页必须提供确认密码输入框"
    );
    let res = send(
        &t.app,
        web_form(
            "",
            &csrf,
            "/join",
            format!(
                "code={code}&email=join-confirm@example.com&password=password-123&password_confirm=password-456&_csrf={csrf}"
            ),
        ),
    )
    .await;
    let status = res.status();
    let body = body_text(res).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "邀请注册也应拒绝不一致密码"
    );
    assert!(
        body.contains("两次输入的密码不一致"),
        "两次密码不同必须当场拦下: {body}"
    );
    let exists: Option<(i64,)> =
        sqlx::query_as("SELECT id FROM tenants WHERE email = 'join-confirm@example.com'")
            .fetch_optional(&t.pool)
            .await
            .unwrap();
    assert!(exists.is_none(), "密码不一致时不应建租户");
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM invites")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(left, 1, "邀请码没用掉，用户应还能重试");
}

#[tokio::test]
async fn account_export_and_delete() {
    let (t, _shared) = newapi_ready().await;
    let (session, csrf) = login(&t).await;
    let res = send(
        &t.app,
        Request::builder()
            .uri("/account/export")
            .header(header::COOKIE, format!("tb_session={session}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let text = body_text(res).await;
    let data: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(data["credentials"].as_array().unwrap().len(), 1);
    assert!(!text.contains("\"tok\""), "导出里不能有凭据明文");

    let res = send(
        &t.app,
        web_form(&session, &csrf, "/account/delete", format!("_csrf={csrf}")),
    )
    .await;
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    for table in ["tenants", "credentials", "tasks", "devices", "runs"] {
        let n: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(&t.pool)
            .await
            .unwrap();
        assert_eq!(n, 0, "{table} 应被级联清空");
    }
    let deleted: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit WHERE action = 'tenant.delete' AND tenant_id IS NULL",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(deleted, 1);
}

#[tokio::test]
async fn site_daily_cap_backs_off_without_calling_the_site() {
    let (t, shared) = newapi_ready().await;
    // 上限设成 0：今天一次都不能再打这个站点
    sqlx::query(
        "INSERT INTO site_limits (site, daily_cap, status) VALUES ('127.0.0.1', 0, 'open')",
    )
    .execute(&t.pool)
    .await
    .unwrap();
    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    let (status, detail) = job(&t, "site-checkin-1").await;
    assert_eq!(status, "queued");
    assert!(detail.contains("配额"), "实际：{detail}");
    assert_eq!(shared.lock().unwrap().gets, 0, "配额用完就不该再访问站点");
    assert!(claim_state(&t).await.is_none());
}

#[tokio::test]
async fn retries_stop_after_the_attempt_limit() {
    let (t, shared) = newapi_ready().await;
    shared.lock().unwrap().post_mode = "rate".into();
    for _ in 0..executor::MAX_ATTEMPTS {
        executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
        // 退避时间绕开，直接让下一轮再到点
        sqlx::query("UPDATE cloud_jobs SET run_at = 0 WHERE tenant_id = ?")
            .bind(t.tenant.0)
            .execute(&t.pool)
            .await
            .unwrap();
    }
    let (status, detail) = job(&t, "site-checkin-1").await;
    assert_eq!(status, "failed");
    assert!(detail.contains("重试次数用尽"), "实际：{detail}");
    assert_eq!(shared.lock().unwrap().posts as i64, executor::MAX_ATTEMPTS);
    assert_eq!(run_outcomes(&t).await, ["failed"]);
}
