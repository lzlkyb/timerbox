//! 云端自带的模型服务：把桌面端「AI 管家」的模型请求转发给上游。
//!
//! 上游密钥只在这个文件里出现：来自环境变量，不进库、不进日志、不进任何响应。
//! 对话内容只在内存里过一手，不落库也不写日志——日志和审计里只有账号、设备、
//! 状态码和耗时。
//!
//! 请求和响应都是 OpenAI 兼容的形状，桌面端不用为「经云端转发」另写一套解析。
//! 没配上游密钥时接口不存在（404），`/api/meta` 里也没有 `ai` 字段，桌面端据此
//! 继续用本地规则或用户自己的密钥。

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{DefaultBodyLimit, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use chrono::NaiveDate;
use serde_json::{Value, json};

use crate::audit;
use crate::models::TenantId;
use crate::state::AppState;
use crate::web::DeviceAuth;

/// 这条路由的请求体上限。全局是 64 KiB，但一份模型请求里有系统提示、任务和账号的
/// 脱敏摘要、工具的参数定义和最近几轮对话，任务多的用户会超过它。
const BODY_LIMIT: usize = 256 * 1024;
/// 单次回复的长度上限，免得一个请求就吃掉大半天的额度。
const MAX_TOKENS_CAP: u64 = 4096;
/// 上游超时。桌面端最长等 120 秒，这里留出余量，别让两边同时放弃。
const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(130);
const UPSTREAM_CONNECT: Duration = Duration::from_secs(10);
/// 每个账号同时进行的请求数。桌面端一次只发一个，超出的多半是失控的脚本。
const PER_TENANT_IN_FLIGHT: u32 = 4;
/// 每个账号每天多少次请求。一轮对话通常 2–4 次。
const DEFAULT_DAILY_LIMIT: u32 = 300;
pub const DEFAULT_UPSTREAM_BASE: &str = "https://apihub.agnes-ai.com/v1";
pub const DEFAULT_MODEL: &str = "agnes-3.0-flash";
/// 透传给桌面端的上游错误说明最多这么长。
const MAX_ERROR_CHARS: usize = 300;

/// 上游模型服务。`Config` 派生了 `Debug`，所以密钥单独包一层，打印时只有星号。
#[derive(Clone)]
pub struct Upstream {
    endpoint: String,
    key: Arc<Secret>,
    model: String,
    daily_limit: u32,
    http: reqwest::Client,
    /// 每个账号今天用了多少、此刻有几个在途。只在内存里，重启清零。
    usage: Arc<Mutex<HashMap<TenantId, Usage>>>,
}

#[derive(Clone)]
struct Secret(String);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(****)")
    }
}

impl fmt::Debug for Upstream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Upstream")
            .field("endpoint", &self.endpoint)
            .field("key", &self.key)
            .field("model", &self.model)
            .field("daily_limit", &self.daily_limit)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy)]
struct Usage {
    day: NaiveDate,
    count: u32,
    in_flight: u32,
}

impl Upstream {
    /// 从环境变量读。没给 `TIMERBOX_AI_UPSTREAM_KEY` 就是没启用，返回 `None`。
    pub fn from_env() -> anyhow::Result<Option<Self>> {
        let Some(key) = crate::config::non_empty("TIMERBOX_AI_UPSTREAM_KEY") else {
            return Ok(None);
        };
        let base = crate::config::env_or("TIMERBOX_AI_UPSTREAM_BASE", DEFAULT_UPSTREAM_BASE);
        let model = crate::config::env_or("TIMERBOX_AI_MODEL", DEFAULT_MODEL);
        let limit = crate::config::env_or("TIMERBOX_AI_DAILY_LIMIT", "");
        let daily_limit = if limit.is_empty() {
            DEFAULT_DAILY_LIMIT
        } else {
            limit
                .parse::<u32>()
                .map_err(|_| anyhow::anyhow!("TIMERBOX_AI_DAILY_LIMIT 必须是整数（0 表示不限）"))?
        };
        // 生产只认 https（本机地址除外）：密钥经明文连接发出去就等于公开
        if !base.starts_with("https://") && !is_loopback(&base) {
            anyhow::bail!("TIMERBOX_AI_UPSTREAM_BASE 必须使用 https（本机地址可以用 http）");
        }
        let upstream = Self::new(&base, key, &model, daily_limit, UPSTREAM_TIMEOUT)
            .map_err(anyhow::Error::msg)?;
        Ok(Some(upstream))
    }

    pub fn new(
        base_url: &str,
        key: String,
        model: &str,
        daily_limit: u32,
        timeout: Duration,
    ) -> Result<Self, String> {
        let model = model.trim();
        if model.is_empty() {
            return Err("TIMERBOX_AI_MODEL 不能为空".into());
        }
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .connect_timeout(UPSTREAM_CONNECT)
            // 带着上游密钥的请求不跟随跳转：跳到哪、谁接住都不受控
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| format!("初始化模型服务客户端失败: {e}"))?;
        Ok(Self {
            endpoint: format!("{}/chat/completions", base_url.trim_end_matches('/')),
            key: Arc::new(Secret(key)),
            model: model.to_string(),
            daily_limit,
            http,
            usage: Arc::default(),
        })
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    /// 每个账号每天的上限；0 表示不限。
    pub fn daily_limit(&self) -> u32 {
        self.daily_limit
    }

    /// 记一次用量并占一个并发名额。额度按账号算，北京时间零点清零。
    fn admit(&self, tenant: TenantId) -> Result<InFlight, Refusal> {
        let today = crate::bjtime::today();
        let mut usage = self.usage.lock().unwrap_or_else(|e| e.into_inner());
        let entry = usage.entry(tenant).or_insert(Usage {
            day: today,
            count: 0,
            in_flight: 0,
        });
        if entry.day != today {
            entry.day = today;
            entry.count = 0;
        }
        if self.daily_limit > 0 && entry.count >= self.daily_limit {
            return Err(Refusal::DailyLimit);
        }
        if entry.in_flight >= PER_TENANT_IN_FLIGHT {
            return Err(Refusal::Busy);
        }
        entry.count += 1;
        entry.in_flight += 1;
        Ok(InFlight {
            usage: Arc::clone(&self.usage),
            tenant,
        })
    }

    /// 上游的正文要是原样带回了密钥，换掉再往外给。
    fn redact(&self, text: String) -> String {
        if self.key.0.chars().count() >= 8 {
            text.replace(self.key.0.as_str(), "[已隐去]")
        } else {
            text
        }
    }
}

fn is_loopback(base: &str) -> bool {
    ["http://127.0.0.1", "http://localhost", "http://[::1]"]
        .iter()
        .any(|prefix| base.starts_with(prefix))
}

#[derive(Debug)]
enum Refusal {
    DailyLimit,
    Busy,
}

/// 一次在途请求的凭据：离开作用域时把并发名额还回去。
struct InFlight {
    usage: Arc<Mutex<HashMap<TenantId, Usage>>>,
    tenant: TenantId,
}

impl Drop for InFlight {
    fn drop(&mut self) {
        if let Some(usage) = self
            .usage
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&self.tenant)
        {
            usage.in_flight = usage.in_flight.saturating_sub(1);
        }
    }
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/device/ai/chat/completions", post(api_chat))
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
}

fn json_response(status: StatusCode, body: String) -> Response {
    (status, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

fn json_err(status: StatusCode, msg: &str) -> Response {
    json_response(status, json!({ "error": msg }).to_string())
}

async fn api_chat(
    State(state): State<AppState>,
    DeviceAuth(dev): DeviceAuth,
    Json(input): Json<Value>,
) -> Response {
    let Some(upstream) = state.config.ai.as_ref() else {
        return json_err(StatusCode::NOT_FOUND, "云端未启用 AI 服务");
    };
    // 先校验再计数：格式不对的请求不该消耗额度
    let request = match forward_body(input, &upstream.model) {
        Ok(request) => request,
        Err(msg) => return json_err(StatusCode::BAD_REQUEST, &msg),
    };
    let actor = format!("device:{}", dev.device_id);
    let _in_flight = match upstream.admit(dev.tenant) {
        Ok(permit) => permit,
        Err(Refusal::DailyLimit) => {
            let msg = format!(
                "这个账号今天的 AI 额度已用完（每天 {} 次），明天再来",
                upstream.daily_limit
            );
            let _ = audit::record(&state.pool, Some(dev.tenant), &actor, "ai.limit", &msg).await;
            return json_err(StatusCode::TOO_MANY_REQUESTS, &msg);
        }
        Err(Refusal::Busy) => {
            return json_err(
                StatusCode::TOO_MANY_REQUESTS,
                "这个账号的 AI 请求太多，请稍后再试",
            );
        }
    };

    let started = Instant::now();
    let relayed = relay(upstream, request).await;
    tracing::info!(
        "AI 转发：账号 {} 设备 {} 上游 {} → HTTP {}，{} 毫秒",
        dev.tenant.0,
        dev.device_id,
        relayed.upstream,
        relayed.status.as_u16(),
        started.elapsed().as_millis()
    );
    if relayed.status.is_server_error() {
        let upstream = if relayed.upstream == 0 {
            "没有应答".to_string()
        } else {
            format!("HTTP {}", relayed.upstream)
        };
        let _ = audit::record(
            &state.pool,
            Some(dev.tenant),
            &actor,
            "ai.relay_failed",
            &format!("上游 {upstream}"),
        )
        .await;
    }
    json_response(relayed.status, relayed.body)
}

struct Relayed {
    status: StatusCode,
    /// 上游的状态码；没连上时是 0
    upstream: u16,
    body: String,
}

/// 把桌面端的请求整成要发给上游的那一份：只放行约定的几个字段，模型名一律用服务器配置的。
fn forward_body(input: Value, model: &str) -> Result<Value, String> {
    if input.get("stream").and_then(Value::as_bool) == Some(true) {
        return Err("只支持非流式请求".into());
    }
    let Some(messages) = input.get("messages").filter(|value| value.is_array()) else {
        return Err("缺少 messages".into());
    };
    let Some(items) = messages.as_array().filter(|items| !items.is_empty()) else {
        return Err("messages 不能为空".into());
    };
    for (index, message) in items.iter().enumerate() {
        let known = message
            .get("role")
            .and_then(Value::as_str)
            .is_some_and(|role| matches!(role, "system" | "user" | "assistant" | "tool"));
        if !known {
            return Err(format!("第 {} 条消息的 role 不合法", index + 1));
        }
    }
    let mut out = json!({ "model": model, "messages": messages, "stream": false });
    if let Some(tools) = input.get("tools").filter(|value| value.is_array()) {
        out["tools"] = tools.clone();
    }
    if let Some(choice) = input.get("tool_choice") {
        out["tool_choice"] = choice.clone();
    }
    if let Some(max_tokens) = input.get("max_tokens").and_then(Value::as_u64) {
        out["max_tokens"] = json!(max_tokens.min(MAX_TOKENS_CAP));
    }
    if let Some(temperature) = input.get("temperature").and_then(Value::as_f64) {
        out["temperature"] = json!(temperature.clamp(0.0, 2.0));
    }
    Ok(out)
}

async fn relay(upstream: &Upstream, request: Value) -> Relayed {
    let sent = upstream
        .http
        .post(&upstream.endpoint)
        .bearer_auth(upstream.key.0.as_str())
        .json(&request)
        .send()
        .await;
    match sent {
        Ok(response) => {
            let status = response.status().as_u16();
            let body = response.text().await.unwrap_or_default();
            classify(upstream, status, body)
        }
        Err(e) if e.is_timeout() => {
            gateway(StatusCode::GATEWAY_TIMEOUT, "模型服务响应超时，请稍后再试")
        }
        Err(e) => {
            tracing::warn!("AI 转发：请求没有发到上游：{}", transport_error(&e));
            gateway(StatusCode::BAD_GATEWAY, "模型服务暂时不可用，请稍后再试")
        }
    }
}

/// 给桌面端的失败应答：只有一句人话，不带上游的内部细节。
fn gateway(status: StatusCode, msg: &str) -> Relayed {
    Relayed {
        status,
        upstream: 0,
        body: json!({ "error": msg }).to_string(),
    }
}

/// 上游的应答换成给桌面端的那一份。成功原样透传；请求本身的问题（400 一类）也原样
/// 告诉桌面端——它靠 400 判断上游认不认 `tools`，据此换一种调用形态。其余的失败
/// 只说「上游出了问题」，不把上游的内部细节和密钥带出去。
fn classify(upstream: &Upstream, status: u16, body: String) -> Relayed {
    let mut out = gateway(StatusCode::BAD_GATEWAY, "模型服务暂时不可用，请稍后再试");
    out.upstream = status;
    match status {
        200..=299 => Relayed {
            status: StatusCode::OK,
            upstream: status,
            body,
        },
        400..=422 if !matches!(status, 401 | 403 | 429) => {
            out.status = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_REQUEST);
            // 上游的错误说明可能原样带回密钥：在这里就隐去，不指望调用方记得
            let summary = upstream.redact(upstream_summary(&body));
            out.body = json!({ "error": summary }).to_string();
            out
        }
        401 | 403 => {
            tracing::error!("AI 转发：上游拒绝了服务器的密钥，请检查 TIMERBOX_AI_UPSTREAM_KEY");
            out.body = json!({ "error": "模型服务配置有误，请联系服务管理员" }).to_string();
            out
        }
        429 => {
            out.status = StatusCode::SERVICE_UNAVAILABLE;
            out.body = json!({ "error": "模型服务繁忙，请稍后再试" }).to_string();
            out
        }
        _ => out,
    }
}

/// 从上游的错误正文里摘一句人话。各家格式不一，依次试常见的那几种。
fn upstream_summary(body: &str) -> String {
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    let message = parsed.as_ref().and_then(|value| {
        value["error"]["message"]
            .as_str()
            .or_else(|| value["error"].as_str())
            .or_else(|| value["message"].as_str())
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    });
    let text = message.unwrap_or_else(|| "模型服务拒绝了这次请求".to_string());
    let mut clipped: String = text.chars().take(MAX_ERROR_CHARS).collect();
    if text.chars().count() > MAX_ERROR_CHARS {
        clipped.push('…');
    }
    clipped
}

/// reqwest 的原始错误里带完整地址和底层细节，日志里只要一句能看懂的话。
fn transport_error(e: &reqwest::Error) -> &'static str {
    if e.is_connect() {
        "连不上上游"
    } else if e.is_decode() {
        "上游的应答无法解析"
    } else {
        "请求没有完成"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "sk-upstream-sentinel-key";

    fn upstream(limit: u32) -> Upstream {
        Upstream::new(
            "https://upstream.example/v1/",
            KEY.into(),
            " server-model ",
            limit,
            UPSTREAM_TIMEOUT,
        )
        .unwrap()
    }

    #[test]
    fn only_the_agreed_fields_reach_the_upstream_and_the_model_is_ours() {
        let input = json!({
            "model": "whatever-the-client-said",
            "messages": [{"role": "user", "content": "你好"}],
            "tools": [{"type": "function", "function": {"name": "task__list"}}],
            "tool_choice": "auto",
            "max_tokens": 1_000_000,
            "temperature": 9.0,
            "stream": false,
            // 这些字段桌面端不会发；发了一律丢掉
            "user": "someone",
            "n": 5,
            "store": true,
        });
        let out = forward_body(input, "server-model").unwrap();
        assert_eq!(out["model"], "server-model");
        assert_eq!(out["messages"][0]["content"], "你好");
        assert_eq!(out["tools"][0]["function"]["name"], "task__list");
        assert_eq!(out["tool_choice"], "auto");
        assert_eq!(out["stream"], false);
        assert_eq!(out["max_tokens"], MAX_TOKENS_CAP);
        assert_eq!(out["temperature"], 2.0);
        for dropped in ["user", "n", "store"] {
            assert!(out.get(dropped).is_none(), "{dropped} 不该发给上游");
        }
    }

    #[test]
    fn malformed_requests_are_refused_before_they_count() {
        let bad = |input: Value| forward_body(input, "server-model").unwrap_err();
        assert_eq!(bad(json!({})), "缺少 messages");
        assert_eq!(bad(json!({"messages": "hi"})), "缺少 messages");
        assert_eq!(bad(json!({"messages": []})), "messages 不能为空");
        assert_eq!(
            bad(json!({"messages": [{"content": "hi"}]})),
            "第 1 条消息的 role 不合法"
        );
        assert_eq!(
            bad(json!({"messages": [{"role": "user"}], "stream": true})),
            "只支持非流式请求"
        );
        // 没有 tools 就不带这个字段
        let out = forward_body(
            json!({"messages": [{"role": "user", "content": "hi"}]}),
            "m",
        )
        .unwrap();
        assert!(out.get("tools").is_none());
        assert!(out.get("max_tokens").is_none());
    }

    #[test]
    fn the_upstream_key_never_shows_in_debug_output_or_error_text() {
        let upstream = upstream(0);
        let printed = format!("{upstream:?}");
        assert!(printed.contains("upstream.example"), "{printed}");
        assert!(!printed.contains(KEY), "Debug 输出里不能有密钥：{printed}");
        let echoed = upstream.redact(format!("Authorization: Bearer {KEY} rejected"));
        assert_eq!(echoed, "Authorization: Bearer [已隐去] rejected");
        assert_eq!(upstream.model(), "server-model");
    }

    #[test]
    fn upstream_failures_become_short_gateways_that_hide_the_key() {
        let upstream = upstream(0);
        let ok = classify(
            &upstream,
            200,
            r#"{"choices":[{"message":{"role":"assistant","content":"好"}}]}"#.into(),
        );
        assert_eq!(ok.status, StatusCode::OK);
        assert!(ok.body.contains("好"));

        let rejected = classify(&upstream, 400, json!({"error": {"message": format!("Unrecognized request argument supplied: tools {KEY}")}}).to_string());
        assert_eq!(
            rejected.status,
            StatusCode::BAD_REQUEST,
            "请求本身的问题原样透传，桌面端靠它换调用形态"
        );
        assert!(rejected.body.contains("Unrecognized request argument"));
        assert!(!rejected.body.contains(KEY), "错误说明里不能带出密钥");

        for (code, expected) in [
            (401, StatusCode::BAD_GATEWAY),
            (403, StatusCode::BAD_GATEWAY),
            (500, StatusCode::BAD_GATEWAY),
            (429, StatusCode::SERVICE_UNAVAILABLE),
        ] {
            let out = classify(
                &upstream,
                code,
                json!({"error": {"message": format!("bad key {KEY}")}}).to_string(),
            );
            assert_eq!(out.status, expected);
            assert_eq!(out.upstream, code);
            assert!(
                !out.body.contains(KEY),
                "上游的内部细节不外传：{}",
                out.body
            );
            assert!(out.body.contains("\"error\""), "{}", out.body);
        }
        assert_eq!(upstream_summary("not json"), "模型服务拒绝了这次请求");
        assert_eq!(
            upstream_summary(r#"{"error":{"message":"  "}}"#),
            "模型服务拒绝了这次请求"
        );
    }

    #[test]
    fn quota_counts_per_account_per_day_and_releases_concurrency_on_drop() {
        let upstream = upstream(2);
        let tenant = TenantId(7);
        let other = TenantId(8);
        let first = upstream.admit(tenant).unwrap();
        let _second = upstream.admit(tenant).unwrap();
        assert!(matches!(upstream.admit(tenant), Err(Refusal::DailyLimit)));
        // 别的账号各有各的额度
        let _other = upstream.admit(other).unwrap();

        // 名额随作用域归还：额度满了，但并发名额已经还回去了
        drop(first);
        drop(_second);
        let usage = upstream.usage.lock().unwrap();
        assert_eq!(usage[&tenant].in_flight, 0);
        assert_eq!(usage[&tenant].count, 2);
        assert_eq!(usage[&other].in_flight, 1);
    }

    #[test]
    fn a_zero_limit_is_unlimited_but_concurrency_is_still_capped() {
        let upstream = upstream(0);
        let tenant = TenantId(1);
        let held: Vec<InFlight> = (0..PER_TENANT_IN_FLIGHT)
            .map(|_| upstream.admit(tenant).unwrap())
            .collect();
        assert!(matches!(upstream.admit(tenant), Err(Refusal::Busy)));
        drop(held);
        assert!(upstream.admit(tenant).is_ok());
    }

    #[test]
    fn an_empty_model_is_refused_and_the_endpoint_loses_its_trailing_slash() {
        assert!(
            Upstream::new(
                "https://x.example/v1",
                KEY.into(),
                "  ",
                1,
                UPSTREAM_TIMEOUT
            )
            .is_err()
        );
        let upstream = upstream(0);
        assert_eq!(
            upstream.endpoint,
            "https://upstream.example/v1/chat/completions"
        );
    }
}
