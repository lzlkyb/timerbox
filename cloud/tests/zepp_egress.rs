//! Zepp 出站出口池：代理路由、绑定稳定、代理故障不回退直连、按出口隔离冷却、管理端只读状态。
//!
//! 上游与代理都是本机 mock（`common::spawn` / `common::spawn_proxy`），不碰真实站点。

mod common;
use common::*;

use timerbox_cloud::zepp::ZeppEgressConfig;

/// 两个刷步账号（凭据 subject = acc-a / acc-b）都挂在同一个设备上。
async fn seed_two_zepp_accounts(t: &T, dev: &device::DeviceAuth) {
    let mut a = snapshot_task("zepp-step", None);
    a.local_id = "zepp-a".into();
    a.name = "账号 A".into();
    a.zepp_account_id = Some("acc-a".into());
    let mut b = snapshot_task("zepp-step", None);
    b.local_id = "zepp-b".into();
    b.name = "账号 B".into();
    b.zepp_account_id = Some("acc-b".into());
    device::replace_snapshot(&t.pool, dev, &[a, b])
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
}

async fn bind_egress(t: &T, dev: &device::DeviceAuth, subject: &str, egress: &str) {
    sqlx::query(
        "INSERT INTO zepp_egress_bindings \
         (tenant_id, device_id, subject, egress_id, created_at, updated_at) \
         VALUES (?, ?, ?, ?, 0, 0)",
    )
    .bind(t.tenant.0)
    .bind(dev.device_id)
    .bind(subject)
    .bind(egress)
    .execute(&t.pool)
    .await
    .unwrap();
}

fn endpoints(origin: &str) -> ZeppEndpoints {
    ZeppEndpoints {
        api_user: origin.to_string(),
        account: origin.to_string(),
        account_cn: origin.to_string(),
        mifit: origin.to_string(),
    }
}

#[tokio::test]
async fn default_config_keeps_direct_only_and_writes_no_bindings() {
    let (t, shared) = zepp_ready().await;
    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    assert_eq!(job(&t, "zepp-step-1").await.0, "done");
    assert_eq!(shared.lock().unwrap().code_calls, 1);
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM zepp_egress_bindings")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(
        rows, 0,
        "只有直连出口时不应写绑定表，行为与引入出口池前一致"
    );
}

#[tokio::test]
async fn accounts_resolve_to_a_stable_egress_and_persist_bindings() {
    let (t, _shared) = zepp_ready().await;
    let dev = cloud_device(&t, "zepp-step", None).await;
    seed_two_zepp_accounts(&t, &dev).await;

    let config = ZeppEgressConfig::parse(Some(
        r#"[{"id":"p1","proxy_url":"socks5://127.0.0.1:1080"},
            {"id":"p2","proxy_url":"socks5://127.0.0.1:1081"}]"#,
    ))
    .unwrap();
    let first_a = config
        .resolve(&t.pool, t.tenant, Some(dev.device_id), "acc-a")
        .await
        .unwrap();
    let again_a = config
        .resolve(&t.pool, t.tenant, Some(dev.device_id), "acc-a")
        .await
        .unwrap();
    assert_eq!(first_a.id(), again_a.id(), "同一账号的出口必须固定");
    let first_b = config
        .resolve(&t.pool, t.tenant, Some(dev.device_id), "acc-b")
        .await
        .unwrap();

    let mut bindings: Vec<(String, String)> = sqlx::query_as(
        "SELECT subject, egress_id FROM zepp_egress_bindings WHERE tenant_id = ? ORDER BY subject",
    )
    .bind(t.tenant.0)
    .fetch_all(&t.pool)
    .await
    .unwrap();
    bindings.sort();
    let mut expected = vec![
        ("acc-a".to_string(), first_a.id().to_string()),
        ("acc-b".to_string(), first_b.id().to_string()),
    ];
    expected.sort();
    assert_eq!(bindings, expected, "首次解析应把两个账号的出口落库");

    let counts = ZeppEgressConfig::binding_counts(&t.pool).await.unwrap();
    let total: i64 = counts.values().sum();
    assert_eq!(total, 2);
}

#[tokio::test]
async fn a_bound_account_sends_all_requests_through_its_egress_proxy() {
    let direct_shared: Shared = Arc::new(Mutex::new(Mock::default()));
    let direct_upstream = spawn(upstream(direct_shared.clone())).await;
    let proxy_shared: Shared = Arc::new(Mutex::new(Mock::default()));
    let proxy_upstream = spawn(upstream(proxy_shared.clone())).await;
    let proxy_state: SharedProxy = Arc::new(Mutex::new(ProxyState::default()));
    let proxy = spawn_proxy(proxy_upstream, proxy_state.clone()).await;

    let mut t = setup().await;
    let dev = cloud_device(&t, "zepp-step", None).await;
    t.cfg.zepp = endpoints(&direct_upstream);
    t.cfg.zepp_egresses = ZeppEgressConfig::parse(Some(&format!(
        r#"[{{"id":"vps1","proxy_url":"http://user:secret@{}"}}]"#,
        proxy.trim_start_matches("http://")
    )))
    .unwrap();
    seed_two_zepp_accounts(&t, &dev).await;
    // A 走代理出口（到 proxy_upstream），B 走直连（到 direct_upstream）
    bind_egress(&t, &dev, "acc-a", "vps1").await;
    bind_egress(&t, &dev, "acc-b", "direct").await;

    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    for task in ["zepp-a", "zepp-b"] {
        let (status, detail) = job(&t, task).await;
        assert_eq!(status, "done", "{task}: {detail}");
    }

    // 直连上游只收到 B 的登录；代理上游只收到 A 的登录，且确实经过了代理
    assert_eq!(
        direct_shared.lock().unwrap().code_calls,
        1,
        "直连出口只该承载绑定到 direct 的账号 B"
    );
    assert_eq!(
        proxy_shared.lock().unwrap().code_calls,
        1,
        "绑定到 vps1 的账号 A 应经代理到达上游"
    );
    let g = proxy_state.lock().unwrap();
    assert!(g.requests > 0, "代理应实际收到请求");
    assert!(
        g.auth.starts_with("Basic "),
        "代理地址里的账号密码应作为代理认证发出，实际：{}",
        g.auth
    );
}

#[tokio::test]
async fn dead_proxy_retries_instead_of_falling_back_to_direct() {
    let shared: Shared = Arc::new(Mutex::new(Mock::default()));
    let upstream_url = spawn(upstream(shared.clone())).await;
    let dead = dead_proxy_url().await;
    let mut t = setup().await;
    let dev = cloud_device(&t, "zepp-step", None).await;
    t.cfg.zepp = endpoints(&upstream_url);
    t.cfg.zepp_egresses = ZeppEgressConfig::parse(Some(&format!(
        r#"[{{"id":"vps1","proxy_url":"{}"}}]"#,
        dead
    )))
    .unwrap();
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
                "verify": true
            }),
        },
    )
    .await
    .unwrap();
    bind_egress(&t, &dev, executor::ZEPP_SUBJECT, "vps1").await;

    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    let (status, detail) = job(&t, "zepp-step-1").await;
    assert_eq!(status, "queued", "代理连不上应排后重试：{detail}");
    assert_eq!(
        shared.lock().unwrap().code_calls,
        0,
        "代理不可用时绝不能静默回退直连：上游登录接口一次都不该被打到"
    );
}

#[tokio::test]
async fn a_cooled_down_egress_does_not_block_other_egresses() {
    let direct_shared: Shared = Arc::new(Mutex::new(Mock::default()));
    let direct_upstream = spawn(upstream(direct_shared.clone())).await;
    let proxy_shared: Shared = Arc::new(Mutex::new(Mock::default()));
    let proxy_upstream = spawn(upstream(proxy_shared.clone())).await;
    let proxy_state: SharedProxy = Arc::new(Mutex::new(ProxyState::default()));
    proxy_state.lock().unwrap().mode = "429".into();
    let proxy = spawn_proxy(proxy_upstream, proxy_state.clone()).await;

    let mut t = setup().await;
    let dev = cloud_device(&t, "zepp-step", None).await;
    t.cfg.zepp = endpoints(&direct_upstream);
    t.cfg.zepp_egresses = ZeppEgressConfig::parse(Some(&format!(
        r#"[{{"id":"vps1","proxy_url":"{}"}}]"#,
        proxy
    )))
    .unwrap();
    seed_two_zepp_accounts(&t, &dev).await;
    bind_egress(&t, &dev, "acc-a", "vps1").await;
    bind_egress(&t, &dev, "acc-b", "direct").await;

    executor::tick(&t.pool, &t.keys, &t.cfg).await.unwrap();
    let (status_a, detail_a) = job(&t, "zepp-a").await;
    assert_eq!(status_a, "queued", "{detail_a}");
    assert!(
        detail_a.contains("冷却") || detail_a.contains("429"),
        "{detail_a}"
    );
    let (status_b, detail_b) = job(&t, "zepp-b").await;
    assert_eq!(
        status_b, "done",
        "出口 vps1 被限流冷却时，走直连的账号不应被牵连：{detail_b}"
    );
    assert_eq!(
        direct_shared.lock().unwrap().code_calls,
        1,
        "直连出口的登录不受代理出口冷却影响"
    );
    assert_eq!(
        proxy_shared.lock().unwrap().code_calls,
        0,
        "代理出口 429 时请求应先被代理挡下，不应到达上游"
    );
    // 只有 vps1 进入冷却，direct 仍在正常工作
    let now = chrono::Utc::now().timestamp();
    assert!(t.cfg.zepp_cooldown.remaining("vps1", now).is_some());
    assert!(t.cfg.zepp_cooldown.remaining("direct", now).is_none());
}

#[tokio::test]
async fn admin_overview_and_ops_page_show_egress_state_without_secrets() {
    let t = setup().await;
    let admin = auth::create_tenant(&t.pool, "admin@example.com", "password-123", true)
        .await
        .unwrap();
    let _ = admin;
    let mut cfg = t.cfg.clone();
    cfg.zepp_egresses = ZeppEgressConfig::parse(Some(
        r#"[{"id":"vps1","proxy_url":"socks5h://user:secret@1.2.3.4:1080"}]"#,
    ))
    .unwrap();
    cfg.zepp_cooldown
        .trip("vps1", chrono::Utc::now().timestamp(), 600);
    let state = AppState::new(t.pool.clone(), Keyring::new([7u8; 32]), cfg);
    let data = admin::overview(&state).await.unwrap();
    let ids: Vec<String> = data.zepp_egresses.iter().map(|e| e.id.clone()).collect();
    assert_eq!(ids, vec!["direct".to_string(), "vps1".to_string()]);
    let vps = data.zepp_egresses.iter().find(|e| e.id == "vps1").unwrap();
    assert_eq!(vps.kind, "socks5");
    assert_eq!(vps.summary, "socks5h://1.2.3.4:1080", "不能带账号密码");
    assert_eq!(vps.bound_accounts, 0);
    assert!(vps.cooldown_seconds > 0, "vps1 应显示冷却剩余秒数");
    let direct = data
        .zepp_egresses
        .iter()
        .find(|e| e.id == "direct")
        .unwrap();
    assert_eq!(direct.cooldown_seconds, 0, "direct 不应受 vps1 冷却影响");
    let json = serde_json::to_string(&data).unwrap();
    assert!(!json.contains("secret"), "管理概览 JSON 不能泄露代理密码");
    assert!(
        include_str!("../templates/admin_ops.html").contains("Zepp 出站出口"),
        "运维页模板应包含出口只读状态区"
    );
}
