//! 云端自带的模型服务：设备鉴权、转发给上游时的密钥替换、额度与错误映射。
//!
//! 这些都要在「真的发出 HTTP 请求」这一层验证：上游收到的是不是服务器上的密钥、
//! 设备令牌有没有被顺手带出去、上游的错误说明里有没有密钥——看代码是看不出来的。

mod device_common;
use device_common::*;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::routing::post;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use timerbox_cloud::config;
use timerbox_cloud::web_ai::Upstream;

/// 服务器上的上游密钥。任何给桌面端的正文、日志之外的输出里都不能出现它。
const UPSTREAM_KEY: &str = "sk-upstream-sentinel-key";
const ANSWER: &str = "官方模型的回答";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Ok,
    /// 请求里带 `tools` 就拒绝，模仿不支持工具调用的上游
    RejectTools,
    Unauthorized,
    ServerError,
    /// 收下请求但不回话，用来验证超时
    Hang,
}

#[derive(Debug, Clone)]
struct Seen {
    headers: HeaderMap,
    body: Value,
}

/// 上游收到的请求，按先后顺序
type SeenLog = Arc<Mutex<Vec<Seen>>>;
/// 假上游此刻的行为，测试中途可以改
type ModeSwitch = Arc<Mutex<Mode>>;

struct FakeUpstream {
    origin: String,
    seen: SeenLog,
    mode: ModeSwitch,
}

impl FakeUpstream {
    fn set(&self, mode: Mode) {
        *self.mode.lock().unwrap() = mode;
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    fn reset(&self) {
        self.seen.lock().unwrap().clear();
    }
}

async fn fake_upstream() -> FakeUpstream {
    let seen: SeenLog = Arc::default();
    let mode: ModeSwitch = Arc::new(Mutex::new(Mode::Ok));
    let app = axum::Router::new()
        .route(
            "/chat/completions",
            post(
                |State((seen, mode)): State<(SeenLog, ModeSwitch)>,
                 headers: HeaderMap,
                 axum::Json(body): axum::Json<Value>| {
                    async move {
                        seen.lock().unwrap().push(Seen {
                            headers,
                            body: body.clone(),
                        });
                        let mode = *mode.lock().unwrap();
                        match mode {
                            Mode::RejectTools if body.get("tools").is_some() => (
                                StatusCode::BAD_REQUEST,
                                axum::Json(json!({
                                    "error": {"message": "Unrecognized request argument supplied: tools",
                                              "type": "invalid_request_error"}
                                })),
                            ),
                            Mode::RejectTools | Mode::Ok => (
                                StatusCode::OK,
                                axum::Json(json!({
                                    "id": "chatcmpl-fake",
                                    "object": "chat.completion",
                                    "model": body["model"].clone(),
                                    "choices": [{
                                        "index": 0,
                                        "message": {"role": "assistant", "content": ANSWER},
                                        "finish_reason": "stop"
                                    }],
                                    "usage": {"prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15}
                                })),
                            ),
                            // 真实的上游会在错误里回显它收到的密钥
                            Mode::Unauthorized => (
                                StatusCode::UNAUTHORIZED,
                                axum::Json(json!({
                                    "error": {"message": format!("Incorrect API key provided: {UPSTREAM_KEY}")}
                                })),
                            ),
                            Mode::ServerError => (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                axum::Json(json!({"error": {"message": "internal detail that must stay inside"}})),
                            ),
                            Mode::Hang => {
                                tokio::time::sleep(Duration::from_secs(3)).await;
                                (StatusCode::OK, axum::Json(json!({"choices": []})))
                            }
                        }
                    }
                },
            ),
        )
        .with_state((Arc::clone(&seen), Arc::clone(&mode)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    FakeUpstream { origin, seen, mode }
}

/// 像线上的 `setup()` 一样搭一台云端，只是配上了模型服务。客户端超时给得很短，
/// 超时用例才不用等两分钟。
async fn setup_ai(upstream: &FakeUpstream, daily_limit: u32) -> TestApp {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("timerbox.db");
    let pool = db::connect(&db_path).await.unwrap();
    let tenant = auth::create_tenant(&pool, "a@example.com", "password-123", false)
        .await
        .unwrap();
    let mut cfg = config::for_tests(db_path, dir.path().join("master.key"));
    cfg.ai = Some(
        Upstream::new(
            &upstream.origin,
            UPSTREAM_KEY.into(),
            "server-model",
            daily_limit,
            Duration::from_secs(1),
        )
        .unwrap(),
    );
    let app = web::router(AppState::new(pool.clone(), Keyring::new([7u8; 32]), cfg));
    TestApp {
        app,
        pool,
        tenant,
        keys: Keyring::new([7u8; 32]),
        _dir: dir,
    }
}

async fn get_meta(t: &TestApp) -> Value {
    let res = send(
        &t.app,
        Request::builder()
            .uri("/api/meta")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    body_json(res).await
}

fn chat(body: Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri("/api/device/ai/chat/completions")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn hello() -> Value {
    json!({
        "model": "model-the-client-asked-for",
        "messages": [{"role": "user", "content": "今天有哪些任务？"}],
        "stream": false,
        "temperature": 0.2,
    })
}

async fn audit_rows(t: &TestApp, action: &str) -> i64 {
    sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM audit WHERE action = ?")
        .bind(action)
        .fetch_one(&t.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn without_an_upstream_key_the_service_does_not_exist() {
    let t = setup().await;
    let meta = get_meta(&t).await;
    assert!(
        meta.get("ai").is_none(),
        "没配上游密钥就不该宣告这个能力：{meta}"
    );
    let (_, token) = pair(&t, "pc").await;
    let res = send_device(&t, &token, chat(hello())).await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(body_json(res).await["error"], json!("云端未启用 AI 服务"));
}

#[tokio::test]
async fn meta_tells_the_desktop_which_model_and_daily_limit_it_offers() {
    let upstream = fake_upstream().await;
    let t = setup_ai(&upstream, 5).await;
    let meta = get_meta(&t).await;
    assert_eq!(
        meta["ai"],
        json!({ "model": "server-model", "dailyLimit": 5 })
    );
}

#[tokio::test]
async fn the_relay_requires_a_device_token() {
    let upstream = fake_upstream().await;
    let t = setup_ai(&upstream, 5).await;

    let res = send(&t.app, chat(hello())).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(body_json(res).await["error"], json!("缺少设备令牌"));

    let res = send_device(&t, "not-a-real-token", chat(hello())).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(body_json(res).await["error"], json!("设备令牌无效或已吊销"));
    assert!(upstream.seen().is_empty(), "没通过鉴权的请求不该打到上游");
}

#[tokio::test]
async fn the_upstream_sees_the_server_key_and_only_the_agreed_fields() {
    let upstream = fake_upstream().await;
    let t = setup_ai(&upstream, 5).await;
    let (_, token) = pair(&t, "pc").await;
    let mut body = hello();
    body["tools"] = json!([{ "type": "function", "function": { "name": "task__list" } }]);
    body["tool_choice"] = json!("auto");
    body["max_tokens"] = json!(9_999_999);
    // 桌面端不会发这些字段；有人发了也不能原样送到上游
    body["user"] = json!("someone");
    body["n"] = json!(3);
    body["store"] = json!(true);

    let res = send_device(&t, &token, chat(body)).await;

    assert_eq!(res.status(), StatusCode::OK, "{}", body_json(res).await);
    let answer = body_json(res).await;
    assert_eq!(answer["choices"][0]["message"]["content"], json!(ANSWER));
    assert_eq!(answer["model"], json!("server-model"));

    let seen = upstream.seen();
    assert_eq!(seen.len(), 1);
    let auth = seen[0]
        .headers
        .get("authorization")
        .unwrap()
        .to_str()
        .unwrap();
    assert_eq!(
        auth,
        format!("Bearer {UPSTREAM_KEY}"),
        "上游收到的是服务器上的密钥"
    );
    let forwarded = &seen[0].body;
    assert_eq!(forwarded["model"], "server-model", "模型名由服务器决定");
    assert_eq!(forwarded["stream"], false);
    assert_eq!(forwarded["max_tokens"], 4096, "回复长度有上限");
    assert_eq!(forwarded["tools"][0]["function"]["name"], "task__list");
    assert_eq!(forwarded["tool_choice"], "auto");
    assert_eq!(forwarded["messages"], hello()["messages"]);
    for dropped in ["user", "n", "store"] {
        assert!(forwarded.get(dropped).is_none(), "{dropped} 不该送到上游");
    }
    // 设备令牌只用来向云端证明身份，不能顺手带给上游
    let whole = format!("{:?}{}", seen[0].headers, forwarded);
    assert!(!whole.contains(&token), "设备令牌被转发给了上游");
}

#[tokio::test]
async fn a_rejected_argument_is_passed_through_so_the_desktop_can_adapt() {
    let upstream = fake_upstream().await;
    let t = setup_ai(&upstream, 5).await;
    let (_, token) = pair(&t, "pc").await;
    upstream.set(Mode::RejectTools);

    let mut with_tools = hello();
    with_tools["tools"] = json!([{ "type": "function", "function": { "name": "task__list" } }]);
    let res = send_device(&t, &token, chat(with_tools)).await;
    // 桌面端靠这个 400 判断上游认不认 tools，再去掉 tools 探一次
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let error = body_json(res).await["error"].as_str().unwrap().to_string();
    assert!(error.contains("Unrecognized request argument"), "{error}");

    let res = send_device(&t, &token, chat(hello())).await;
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn the_daily_limit_stops_forwarding_for_the_rest_of_the_day() {
    let upstream = fake_upstream().await;
    let t = setup_ai(&upstream, 2).await;
    let (_, token) = pair(&t, "pc").await;
    for _ in 0..2 {
        let res = send_device(&t, &token, chat(hello())).await;
        assert_eq!(res.status(), StatusCode::OK);
    }

    let res = send_device(&t, &token, chat(hello())).await;

    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    let error = body_json(res).await["error"].as_str().unwrap().to_string();
    assert!(
        error.contains("额度") && error.contains("每天 2 次"),
        "{error}"
    );
    assert_eq!(upstream.seen().len(), 2, "超额的请求不该再打到上游");
    assert_eq!(audit_rows(&t, "ai.limit").await, 1, "额度用完记一条审计");
    assert_eq!(
        audit_rows(&t, "ai.relay_failed").await,
        0,
        "正常转发不写审计"
    );
}

#[tokio::test]
async fn upstream_auth_and_server_errors_become_gateways_without_leaking_the_key() {
    let upstream = fake_upstream().await;
    let t = setup_ai(&upstream, 5).await;
    let (_, token) = pair(&t, "pc").await;

    for (mode, expected) in [
        (Mode::Unauthorized, "模型服务配置有误，请联系服务管理员"),
        (Mode::ServerError, "模型服务暂时不可用，请稍后再试"),
    ] {
        upstream.set(mode);
        let res = send_device(&t, &token, chat(hello())).await;
        assert_eq!(res.status(), StatusCode::BAD_GATEWAY);
        let body = body_json(res).await;
        assert_eq!(body["error"], json!(expected));
        let whole = body.to_string();
        assert!(
            !whole.contains(UPSTREAM_KEY),
            "上游回显的密钥漏给了桌面端：{whole}"
        );
        assert!(
            !whole.contains("internal detail"),
            "上游的内部细节不外传：{whole}"
        );
    }
    // 同一个账号的连续故障按十分钟节流：两条错误只留一条，别把审计写满
    assert_eq!(
        audit_rows(&t, "ai.relay_failed").await,
        1,
        "上游故障要记审计，但同一账号短时间内只记一条"
    );
}

#[tokio::test]
async fn membership_tier_sets_the_daily_limit_and_quota_headers() {
    let upstream = fake_upstream().await;
    // 全局兜底 5 次；打开会员开关后按档位：Free 30 / Plus 200
    let t = setup_ai(&upstream, 5).await;
    let (_, token) = pair(&t, "pc").await;
    timerbox_cloud::settings::set(&t.pool, timerbox_cloud::membership::ENABLED, "1")
        .await
        .unwrap();

    // Free：上限 30 而不是全局的 5
    let res = send_device(&t, &token, chat(hello())).await;
    assert_eq!(res.status(), StatusCode::OK, "{}", body_json(res).await);
    assert_eq!(res.headers().get("x-ai-daily-limit").unwrap(), "30");
    assert_eq!(res.headers().get("x-ai-remaining").unwrap(), "29");

    // 升到 Plus：同一账号上限变 200，剩余按当天用量算（已用 1 次 → 199）
    timerbox_cloud::membership_ops::grant_batch(
        &t.pool,
        timerbox_cloud::membership_ops::GrantBatch {
            operator: "test",
            batch_key: "ai-relay-plus",
            tier: timerbox_cloud::membership::Tier::Plus,
            months: 1,
            days: 0,
            tenant_ids: &[t.tenant.0],
            reason: "AI 额度分档测试",
        },
    )
    .await
    .unwrap();
    let res = send_device(&t, &token, chat(hello())).await;
    assert_eq!(res.status(), StatusCode::OK, "{}", body_json(res).await);
    assert_eq!(res.headers().get("x-ai-daily-limit").unwrap(), "200");
    assert_eq!(res.headers().get("x-ai-remaining").unwrap(), "198");

    // 开关关闭（灰度前）：Free 回落全局默认 5 次
    timerbox_cloud::settings::set(&t.pool, timerbox_cloud::membership::ENABLED, "0")
        .await
        .unwrap();
    let t2 = setup_ai(&fake_upstream().await, 5).await;
    let (_, token2) = pair(&t2, "pc").await;
    let res = send_device(&t2, &token2, chat(hello())).await;
    assert_eq!(res.status(), StatusCode::OK, "{}", body_json(res).await);
    assert_eq!(res.headers().get("x-ai-daily-limit").unwrap(), "5");
    assert_eq!(res.headers().get("x-ai-remaining").unwrap(), "4");
}

#[tokio::test]
async fn a_slow_upstream_times_out_instead_of_hanging_the_device() {
    let upstream = fake_upstream().await;
    // 客户端超时 1 秒，上游要 3 秒才回话
    let t = setup_ai(&upstream, 5).await;
    let (_, token) = pair(&t, "pc").await;
    upstream.set(Mode::Hang);

    let started = std::time::Instant::now();
    let res = send_device(&t, &token, chat(hello())).await;

    assert_eq!(res.status(), StatusCode::GATEWAY_TIMEOUT);
    assert_eq!(
        body_json(res).await["error"],
        json!("模型服务响应超时，请稍后再试")
    );
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "没有等上游回话就放弃了"
    );
}

#[tokio::test]
async fn large_requests_pass_up_to_the_route_limit() {
    let upstream = fake_upstream().await;
    let t = setup_ai(&upstream, 5).await;
    let (_, token) = pair(&t, "pc").await;

    // 全局上限是 64 KiB；任务多的用户一份请求就会超过它
    let mut big = hello();
    big["messages"] = json!([{ "role": "user", "content": "长".repeat(60_000) }]);
    let res = send_device(&t, &token, chat(big.clone())).await;
    assert_eq!(res.status(), StatusCode::OK, "{}", body_json(res).await);
    let forwarded = &upstream.seen()[0].body;
    assert_eq!(
        forwarded["messages"][0]["content"]
            .as_str()
            .unwrap()
            .chars()
            .count(),
        60_000
    );

    // 超过这条路由的上限就拒掉，也不打到上游
    upstream.reset();
    big["messages"] = json!([{ "role": "user", "content": "长".repeat(200_000) }]);
    let res = send_device(&t, &token, chat(big)).await;
    assert_eq!(res.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert!(upstream.seen().is_empty());
}

#[tokio::test]
async fn malformed_bodies_never_reach_the_upstream() {
    let upstream = fake_upstream().await;
    let t = setup_ai(&upstream, 5).await;
    let (_, token) = pair(&t, "pc").await;

    for (body, expected) in [
        (json!({ "messages": [] }), "messages 不能为空"),
        (json!({ "messages": "今天有哪些任务？" }), "缺少 messages"),
        (
            json!({ "messages": [{ "content": "hi" }] }),
            "第 1 条消息的 role 不合法",
        ),
        (
            json!({ "messages": [{ "role": "robot", "content": "hi" }], "stream": true }),
            "第 1 条消息的 role 不合法",
        ),
    ] {
        let res = send_device(&t, &token, chat(body)).await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        assert_eq!(body_json(res).await["error"], json!(expected));
    }
    assert!(upstream.seen().is_empty());
}
