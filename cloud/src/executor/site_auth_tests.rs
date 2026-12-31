use super::*;
use crate::credentials::CredentialInput;
use crate::daily::Site;
use crate::device;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

async fn spawn(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

/// 一条已排下的作业 + 已上传凭据所需的最小环境。
struct Env {
    pool: SqlitePool,
    keys: Keyring,
    tenant: TenantId,
    device_id: i64,
    job: Job,
    origin: String,
    // 连接池会按需新建连接，测试结束前必须保留 SQLite 所在目录。
    _dir: tempfile::TempDir,
}

async fn env(email: &str, seed: u8, site: Site, payload: Value, app: Router) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = crate::config::for_tests(dir.path().join("db"), dir.path().join("key"));
    cfg.allow_private_sites = true;
    let pool = crate::db::connect(&cfg.db).await.unwrap();
    let tenant = auth::create_tenant(&pool, email, "password-123", false)
        .await
        .unwrap();
    let keys = Keyring::new([seed; 32]);
    let dev = device::register(&pool, tenant, "pc").await.unwrap().auth;
    let origin = spawn(app).await;
    let subject = "t-1";
    credentials::upsert(
        &pool,
        &keys,
        tenant,
        dev.device_id,
        "pc",
        &CredentialInput {
            kind: site.credential().into(),
            subject: subject.into(),
            label: "t".into(),
            origin: site.origin().into(),
            payload,
        },
    )
    .await
    .unwrap();
    let task = device::SnapshotTask {
        local_id: subject.into(),
        kind: site.kind().into(),
        name: "t".into(),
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
    device::replace_snapshot(&pool, &dev, &[task])
        .await
        .unwrap();
    seed_due_jobs(&pool).await.unwrap();
    let job = claim_due(&pool, 8)
        .await
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    Env {
        pool,
        keys,
        tenant,
        device_id: dev.device_id,
        job,
        origin,
        _dir: dir,
    }
}

fn ctx<'a>(e: &'a Env, site: Site, payload: &'a Value) -> SiteCtx<'a> {
    SiteCtx {
        pool: &e.pool,
        keys: &e.keys,
        tenant: e.tenant,
        device_id: e.device_id,
        cred_kind: site.credential(),
        subject: "t-1",
        account: "acct",
        password: "",
        job: &e.job,
        payload,
        site,
        origin: e.origin.clone(),
        refresh_origin: e.origin.clone(),
        allow_private: true,
    }
}

fn wb_auth(token: &str, refresh: &str) -> Value {
    json!({
        "token": token, "uid": "uid-1", "domain": "www.codebuddy.cn",
        "refresh_token": refresh, "expires_at": 0, "refresh_expires_at": 0
    })
}

fn xc_auth(token: &str, refresh: &str) -> Value {
    json!({"token": token, "refresh_token": refresh, "expires_at": 0, "login": "xc@example.org"})
}

/// 过期令牌被拒（401）后先续期再重试一次：凭据没记 expires_at 时，
/// 首次请求才会撞 401；续期拿到新令牌后重试成功，且续期后的整份凭据要写回。
#[tokio::test]
async fn workbuddy_401_triggers_refresh_then_succeeds() {
    let site = Site::Workbuddy;
    let calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let refreshed = Arc::new(AtomicBool::new(false));
    let refresh_seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let (s_ref, s_seen) = (refreshed.clone(), calls.clone());
    let (r_seen, r_done) = (refresh_seen.clone(), refreshed.clone());
    let status = post(move |headers: axum::http::HeaderMap| {
        let (refreshed, seen) = (s_ref.clone(), s_seen.clone());
        async move {
            let auth = headers["authorization"].to_str().unwrap().to_string();
            seen.lock().unwrap().push(auth.clone());
            if auth == "Bearer old-access" && !refreshed.load(Ordering::SeqCst) {
                return (StatusCode::UNAUTHORIZED, Json(json!({})));
            }
            (
                StatusCode::OK,
                Json(json!({"code": 0, "data": {"active": true, "today_checked_in": true}})),
            )
        }
    });
    let refresh = post(move |headers: axum::http::HeaderMap| {
        let (seen, done) = (r_seen.clone(), r_done.clone());
        async move {
            let rt = headers["x-refresh-token"].to_str().unwrap().to_string();
            seen.lock().unwrap().push(rt);
            done.store(true, Ordering::SeqCst);
            Json(json!({"code": 0, "data": {
                "accessToken": "new-access", "refreshToken": "new-refresh",
                "uid": "uid-2", "enterpriseId": "team-2",
                "domain": "www.codebuddy.cn", "expiresIn": 3600, "refreshExpiresIn": 86400
            }}))
        }
    });
    let app = Router::new()
        .route("/v2/billing/meter/checkin-activity-status", status)
        .route("/v2/plugin/auth/token/refresh", refresh);
    let auth = wb_auth("old-access", "old-refresh");
    let e = env("wb@example.org", 9, site, auth.clone(), app).await;

    let verdict = run_workbuddy(&ctx(&e, site, &auth)).await.unwrap();
    let Verdict::Already {
        balance: Some(readings),
        ..
    } = verdict
    else {
        panic!("已签到但读不到余额也应保留账号归属：{verdict:?}");
    };
    assert!(readings.get("balance").is_none());
    assert_eq!(
        calls.lock().unwrap().as_slice(),
        ["Bearer old-access", "Bearer new-access"],
        "首次 401 后应续期并用新令牌重试"
    );
    assert_eq!(refresh_seen.lock().unwrap().as_slice(), ["old-refresh"]);

    // 续期后的凭据整份写回：下一次打开看到的是轮换后的令牌
    let opened = credentials::open(
        &e.pool,
        &e.keys,
        e.tenant,
        e.device_id,
        site.credential(),
        "t-1",
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(opened.payload["token"], "new-access");
    assert_eq!(opened.payload["refresh_token"], "new-refresh");
    assert_eq!(opened.payload["uid"], "uid-2");
    assert_eq!(opened.payload["enterprise_id"], "team-2");
    assert_eq!(
        readings["receipt_account_key"].as_str(),
        crate::daily::WorkbuddyAuth::from_payload(&opened.payload)
            .receipt_account_key(site)
            .as_deref()
    );
    assert_ne!(
        readings["receipt_account_key"].as_str(),
        crate::daily::WorkbuddyAuth::from_payload(&auth)
            .receipt_account_key(site)
            .as_deref()
    );
}

/// 星驰同理：access_token 过期（expires_at 未记）撞 401 → 续期 → 重试成功，
/// refresh_token 轮换后整份写回。
#[tokio::test]
async fn xingchi_401_triggers_renew_then_succeeds() {
    let site = Site::Xingchi;
    let today = crate::daily::today();
    let calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let refreshed = Arc::new(AtomicBool::new(false));
    let refresh_seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let (s_ref, s_seen) = (refreshed.clone(), calls.clone());
    let (r_seen, r_done) = (refresh_seen.clone(), refreshed.clone());
    let status = axum::routing::get(move |headers: axum::http::HeaderMap| {
        let (refreshed, seen) = (s_ref.clone(), s_seen.clone());
        async move {
            let auth = headers["authorization"].to_str().unwrap().to_string();
            seen.lock().unwrap().push(auth.clone());
            if auth == "Bearer old-access" && !refreshed.load(Ordering::SeqCst) {
                return (StatusCode::UNAUTHORIZED, Json(json!({})));
            }
            (
                StatusCode::OK,
                Json(json!({"code": 0, "data": {
                    "enabled": true, "claimed_today": true, "amount": 300, "today": today
                }})),
            )
        }
    });
    let refresh = post(move |Json(body): Json<Value>| {
        let (seen, done) = (r_seen.clone(), r_done.clone());
        async move {
            seen.lock().unwrap().push(
                body["refresh_token"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            );
            done.store(true, Ordering::SeqCst);
            Json(json!({"code": 0, "data": {
                "access_token": "new-access", "refresh_token": "new-refresh", "expires_in": 3600
            }}))
        }
    });
    let app = Router::new()
        .route("/api/v1/user/checkin", status)
        .route("/api/v1/auth/refresh", refresh);
    let auth = xc_auth("old-access", "old-refresh");
    let e = env("xc@example.org", 11, site, auth.clone(), app).await;
    assert!(e.pool.connect_options().get_filename().is_file());

    let verdict = run_xingchi(&ctx(&e, site, &auth)).await.unwrap();
    assert!(
        matches!(verdict, Verdict::Already { .. } | Verdict::Done { .. }),
        "{verdict:?}"
    );
    assert_eq!(
        calls.lock().unwrap().as_slice(),
        ["Bearer old-access", "Bearer new-access"],
        "首次 401 后应续期并用新令牌重试"
    );
    assert_eq!(refresh_seen.lock().unwrap().as_slice(), ["old-refresh"]);
    let opened = credentials::open(
        &e.pool,
        &e.keys,
        e.tenant,
        e.device_id,
        site.credential(),
        "t-1",
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(opened.payload["token"], "new-access");
    assert_eq!(opened.payload["refresh_token"], "new-refresh");
}

fn mm_auth(token: &str, refresh: &str) -> Value {
    json!({"token": token, "refresh_token": refresh, "expires_at": 0, "login": "mm@example.org"})
}

/// MiniMax Code：状态接口要求签名头，首次 401 后先续期再重试一次，轮换后的令牌
/// 整份写回；签到路径先查询再领取，均带 x-signature / yy。
#[tokio::test]
async fn minimax_401_triggers_refresh_then_succeeds() {
    let site = Site::Minimax;
    let status_calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let refreshed = Arc::new(AtomicBool::new(false));
    let refresh_seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let claim_seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let claimed = Arc::new(AtomicBool::new(false));
    let (s_ref, s_seen) = (refreshed.clone(), status_calls.clone());
    let (s_claimed, s_done_claim) = (claimed.clone(), claimed.clone());
    let (r_seen, r_done) = (refresh_seen.clone(), refreshed.clone());
    let status = axum::routing::get(move |headers: axum::http::HeaderMap| {
        let (refreshed, seen) = (s_ref.clone(), s_seen.clone());
        let (claimed, _) = (s_claimed.clone(), s_done_claim.clone());
        async move {
            let auth = headers["authorization"].to_str().unwrap().to_string();
            // 签名头必须存在，否则服务端会判 invalid signature
            assert!(
                headers.contains_key("x-signature") && headers.contains_key("yy"),
                "缺少签名头"
            );
            seen.lock().unwrap().push(auth.clone());
            if auth == "Bearer old-access" && !refreshed.load(Ordering::SeqCst) {
                return (StatusCode::UNAUTHORIZED, Json(json!({})));
            }
            let day_status = if claimed.load(Ordering::SeqCst) { 3 } else { 1 };
            (
                StatusCode::OK,
                Json(json!({"base_resp": {"status_code": 0}, "data": {"days": [
                    {"day_no": 1, "status": day_status, "points": 400, "is_today": true}
                ]}})),
            )
        }
    });
    let (c_claimed, c_seen) = (claimed.clone(), claim_seen.clone());
    let claim = post(move |headers: axum::http::HeaderMap| {
        let (flag, seen) = (c_claimed.clone(), c_seen.clone());
        async move {
            assert!(headers.contains_key("x-signature") && headers.contains_key("yy"));
            seen.lock()
                .unwrap()
                .push(headers["authorization"].to_str().unwrap().to_string());
            flag.store(true, Ordering::SeqCst);
            Json(json!({"base_resp": {"status_code": 0}, "data": {
                "claim_result": 1, "points": 400, "day_no": 1
            }}))
        }
    });
    let refresh = post(move |body: String| {
        let (seen, done) = (r_seen.clone(), r_done.clone());
        async move {
            // 续期走 x-www-form-urlencoded：grant_type=refresh_token&refresh_token=...
            let decoded = url::form_urlencoded::parse(body.as_bytes())
                .into_owned()
                .collect::<std::collections::HashMap<_, _>>();
            seen.lock()
                .unwrap()
                .push(decoded.get("refresh_token").cloned().unwrap_or_default());
            assert_eq!(
                decoded.get("grant_type").map(String::as_str),
                Some("refresh_token")
            );
            done.store(true, Ordering::SeqCst);
            Json(json!({
                "access_token": "new-access", "refresh_token": "new-refresh",
                "token_type": "Bearer", "expires_in": 3600
            }))
        }
    });
    let app = Router::new()
        .route("/minimax-cloud/api/v1/signin/status", status)
        .route("/minimax-cloud/api/v1/signin/claim", claim)
        .route("/oauth2/token", refresh);
    let auth = mm_auth("old-access", "old-refresh");
    let e = env("mm@example.org", 17, site, auth.clone(), app).await;

    let verdict = run_minimax(&ctx(&e, site, &auth)).await.unwrap();
    assert!(matches!(verdict, Verdict::Done { .. }), "{verdict:?}");
    assert_eq!(
        status_calls.lock().unwrap().as_slice(),
        [
            "Bearer old-access",
            "Bearer new-access",
            "Bearer new-access"
        ],
        "首次 401 后应续期并用新令牌重试，提交后再回查一次状态"
    );
    assert_eq!(refresh_seen.lock().unwrap().as_slice(), ["old-refresh"]);
    assert_eq!(claim_seen.lock().unwrap().as_slice(), ["Bearer new-access"]);

    // 续期后的凭据整份写回：下一次打开看到的是轮换后的令牌
    let opened = credentials::open(
        &e.pool,
        &e.keys,
        e.tenant,
        e.device_id,
        site.credential(),
        "t-1",
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(opened.payload["token"], "new-access");
    assert_eq!(opened.payload["refresh_token"], "new-refresh");
}

/// 续期本身失败（refresh_token 已失效）仍然是「需重新授权」，不能误报成成功或无限重试。
#[tokio::test]
async fn workbuddy_401_with_dead_refresh_token_is_needs_auth() {
    let site = Site::Workbuddy;
    let app = Router::new()
        .route(
            "/v2/billing/meter/checkin-activity-status",
            post(|| async { (StatusCode::UNAUTHORIZED, Json(json!({}))) }),
        )
        .route(
            "/v2/plugin/auth/token/refresh",
            post(|| async {
                (
                    StatusCode::UNAUTHORIZED,
                    Json(json!({"error": "invalid_grant"})),
                )
            }),
        );
    let auth = wb_auth("old-access", "dead-refresh");
    let e = env("dead@example.org", 13, site, auth.clone(), app).await;
    let verdict = run_workbuddy(&ctx(&e, site, &auth)).await.unwrap();
    match verdict {
        Verdict::NeedsAuth { detail } => assert!(detail.contains("重新登录"), "{detail}"),
        other => panic!("应判为需重新授权，实际：{other:?}"),
    }
}
