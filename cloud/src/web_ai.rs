use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use chrono::NaiveDate;
use futures_util::Stream;
use serde_json::{Value, json};

use crate::audit;
use crate::models::TenantId;
use crate::state::AppState;
use crate::web::DeviceAuth;

/// 这条路由的请求体上限。全局是 64 KiB，但一份模型请求里有系统提示、任务和账号的
/// 脱敏摘要、工具的参数定义和最近几轮对话，任务多的用户会超过它。
const BODY_LIMIT: usize = 256 * 1024;
/// 一条请求里所有消息加起来最多这么多字。请求体上限挡的是字节，这里挡的是
/// 「一次塞进几万字」：上游按 token 收费，超长的请求对它也是负担。
const MAX_PROMPT_CHARS: usize = 60_000;
/// 上游应答最多留这么多字节。正常的回复几 KB；超过多半是上游出错了。
const MAX_REPLY_BYTES: usize = 1024 * 1024;
/// 单次回复的长度上限，免得一个请求就吃掉大半天的额度。
const MAX_TOKENS_CAP: u64 = 4096;
/// 上游超时。桌面端最长等 120 秒，这里留出余量，别让两边同时放弃。
const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(130);
const UPSTREAM_CONNECT: Duration = Duration::from_secs(10);
/// 流式应答最多转发这么多字节，和整份应答的上限一致。
const MAX_STREAM_BYTES: usize = MAX_REPLY_BYTES;
/// 成功应答带回来的今日额度：桌面端据此在输入区显示剩余次数。
const AI_LIMIT_HEADER: &str = "x-ai-daily-limit";
const AI_REMAINING_HEADER: &str = "x-ai-remaining";
/// 每个账号同时进行的请求数。桌面端一次只发一个，超出的多半是失控的脚本。
const PER_TENANT_IN_FLIGHT: u32 = 4;
/// 每台设备同时进行的请求数。同一台电脑同时开两个会话是上限了。
const PER_DEVICE_IN_FLIGHT: u32 = 2;
/// 同一台设备在一小段时间里最多发这么多次。一轮对话要 2–4 次，留出重试的余量；
/// 真有人在刷时，30 秒里发不了第 9 条。
const DEVICE_RATE_BURST: u32 = 8;
const DEVICE_RATE_WINDOW: Duration = Duration::from_secs(30);
/// 每台设备每天的请求数。一个账号下设备多了，单台设备也不该把额度全吃掉。
const DEVICE_DAILY_LIMIT: u32 = 200;
/// 每个账号每天多少次请求。一轮对话通常 2–4 次。
const DEFAULT_DAILY_LIMIT: u32 = 300;
/// Agnes 上游基址。2026-12-18 实测 `apihub.agnes-ai.com` 在国内网络被 DNS 污染 /
/// 443 超时，同一把密钥对 `apihub.agnes-ai.cn` 正常（`api.agnes-ai.cn` 是官网会 401）。
/// 服务器仍可用 `TIMERBOX_AI_UPSTREAM_BASE` 覆盖。
pub const DEFAULT_UPSTREAM_BASE: &str = "https://apihub.agnes-ai.cn/v1";
pub const DEFAULT_MODEL: &str = "agnes-3.0-flash";
/// 透传给桌面端的上游错误说明最多这么长。
const MAX_ERROR_CHARS: usize = 300;
/// 额度用完和上游故障的审计按账号节流：一直刷屏时不要把审计写满。
const LIMIT_AUDIT_GAP: Duration = Duration::from_secs(3600);
const FAILURE_AUDIT_GAP: Duration = Duration::from_secs(600);
/// 内存计数表的上限：超过后清掉过期的键，避免租户 / 设备长期增长把内存撑大。
const MAX_TRACKED_KEYS: usize = 4096;
/// 单次请求最多放行多少个工具定义。
const MAX_TOOLS: usize = 64;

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
    /// 每台设备的在途、当天用量和上次请求的时间。
    devices: Arc<Mutex<HashMap<i64, DeviceUsage>>>,
    /// 审计节流：这个账号上次写「额度用完」「上游故障」是什么时候。
    audits: Arc<Mutex<HashMap<TenantId, AuditTimes>>>,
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

#[derive(Debug, Clone, Copy, Default)]
struct DeviceUsage {
    day: NaiveDate,
    count: u32,
    in_flight: u32,
    /// 这一小段时间从什么时候开始、已经发了几条
    window: Option<Instant>,
    window_count: u32,
}

#[derive(Debug, Clone, Copy, Default)]
struct AuditTimes {
    limit: Option<Instant>,
    failure: Option<Instant>,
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
            devices: Arc::default(),
            audits: Arc::default(),
        })
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    /// 全局配置的每账号每日上限；0 表示不限。会员档位有额度时以档位为准（见 [`Self::effective_limit`]）。
    pub fn daily_limit(&self) -> u32 {
        self.daily_limit
    }

    /// 实际生效的每日上限：会员档位给了额度就用档位值（Free 30 … Max 800），
    /// 否则（会员开关关闭时 Free / 未配置档位）沿用全局 `TIMERBOX_AI_DAILY_LIMIT`。
    pub fn effective_limit(&self, tier_limit: u32) -> u32 {
        if tier_limit > 0 {
            tier_limit
        } else {
            self.daily_limit
        }
    }

    /// 这个账号今天还剩多少次。不限额度时返回 `None`；当天没用过时是满额。
    fn remaining_with(&self, tenant: TenantId, limit: u32) -> Option<u32> {
        if limit == 0 {
            return None;
        }
        let today = crate::bjtime::today();
        let usage = self.usage.lock().unwrap_or_else(|e| e.into_inner());
        let used = usage
            .get(&tenant)
            .filter(|entry| entry.day == today)
            .map_or(0, |entry| entry.count);
        Some(limit.saturating_sub(used))
    }

    /// 按全局上限看今日剩余（仅测试与不分档位的调用点用）。
    #[cfg(test)]
    fn remaining(&self, tenant: TenantId) -> Option<u32> {
        self.remaining_with(tenant, self.daily_limit)
    }

    /// 记一次用量并占一个并发名额（按全局上限；仅测试用，线上走 `admit_with` 传档位上限）。
    #[cfg(test)]
    fn admit(&self, tenant: TenantId, device: i64) -> Result<InFlight, Refusal> {
        self.admit_with(tenant, device, self.daily_limit)
    }

    /// 记一次用量并占一个并发名额。额度按账号算，北京时间零点清零。
    fn admit_with(&self, tenant: TenantId, device: i64, limit: u32) -> Result<InFlight, Refusal> {
        let today = crate::bjtime::today();
        let now = Instant::now();
        // 先看设备：同一台电脑一秒发好几条，是脚本在刷，不是人在说话
        {
            let mut devices = self.devices.lock().unwrap_or_else(|e| e.into_inner());
            if devices.len() > MAX_TRACKED_KEYS {
                devices.retain(|_, entry| entry.day == today || entry.in_flight > 0);
            }
            let entry = devices.entry(device).or_insert(DeviceUsage {
                day: today,
                ..DeviceUsage::default()
            });
            if entry.day != today {
                entry.day = today;
                entry.count = 0;
            }
            if entry.count >= DEVICE_DAILY_LIMIT {
                return Err(Refusal::DeviceLimit);
            }
            if entry.in_flight >= PER_DEVICE_IN_FLIGHT {
                return Err(Refusal::Busy);
            }
            if entry
                .window
                .is_none_or(|start| now.duration_since(start) >= DEVICE_RATE_WINDOW)
            {
                entry.window = Some(now);
                entry.window_count = 0;
            }
            if entry.window_count >= DEVICE_RATE_BURST {
                return Err(Refusal::TooFast);
            }
            entry.window_count += 1;
            entry.count += 1;
            entry.in_flight += 1;
        }
        let mut usage = self.usage.lock().unwrap_or_else(|e| e.into_inner());
        if usage.len() > MAX_TRACKED_KEYS {
            usage.retain(|_, entry| entry.day == today || entry.in_flight > 0);
        }
        let entry = usage.entry(tenant).or_insert(Usage {
            day: today,
            count: 0,
            in_flight: 0,
        });
        if entry.day != today {
            entry.day = today;
            entry.count = 0;
        }
        if limit > 0 && entry.count >= limit {
            // 账号额度满了：刚占下的设备名额也还回去
            self.release_device(device);
            return Err(Refusal::DailyLimit);
        }
        if entry.in_flight >= PER_TENANT_IN_FLIGHT {
            self.release_device(device);
            return Err(Refusal::Busy);
        }
        entry.count += 1;
        entry.in_flight += 1;
        Ok(InFlight {
            usage: Arc::clone(&self.usage),
            devices: Arc::clone(&self.devices),
            tenant,
            device,
            refunded: false,
        })
    }

    fn release_device(&self, device: i64) {
        if let Some(entry) = self
            .devices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&device)
        {
            entry.in_flight = entry.in_flight.saturating_sub(1);
            entry.count = entry.count.saturating_sub(1);
        }
    }

    /// 上游的正文要是原样带回了密钥，换掉再往外给。
    fn redact(&self, text: String) -> String {
        let out = if self.key.0.chars().count() >= 8 {
            text.replace(self.key.0.as_str(), "[已隐去]")
        } else {
            text
        };
        // 精确替换之外再按常见形态兜底：上游可能把密钥打码、截断或换个写法回显
        scrub_secret_patterns(&out)
    }

    /// 这一条审计该不该现在写：同一种事按账号节流，一小时或十分钟最多一条。
    fn should_audit(&self, tenant: TenantId, kind: &'static str) -> bool {
        let now = Instant::now();
        let mut audits = self.audits.lock().unwrap_or_else(|e| e.into_inner());
        if audits.len() > MAX_TRACKED_KEYS {
            audits.retain(|_, times| {
                times
                    .limit
                    .is_some_and(|at| now.duration_since(at) < LIMIT_AUDIT_GAP)
                    || times
                        .failure
                        .is_some_and(|at| now.duration_since(at) < FAILURE_AUDIT_GAP)
            });
        }
        let times = audits.entry(tenant).or_default();
        let (slot, gap) = if kind == "limit" {
            (&mut times.limit, LIMIT_AUDIT_GAP)
        } else {
            (&mut times.failure, FAILURE_AUDIT_GAP)
        };
        if slot.is_some_and(|last| now.duration_since(last) < gap) {
            return false;
        }
        *slot = Some(now);
        true
    }
}

/// 是不是本机地址。按 URL 的主机名判断，不做前缀比较——`http://127.0.0.1.evil.com`
/// 以前缀看是「本机」，实际是别人的服务器。
fn is_loopback(base: &str) -> bool {
    let Ok(url) = url::Url::parse(base) else {
        return false;
    };
    if url.scheme() != "http" {
        return false;
    }
    match url.host() {
        Some(url::Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

#[derive(Debug)]
enum Refusal {
    DailyLimit,
    DeviceLimit,
    Busy,
    TooFast,
}

/// 一次在途请求的凭据：离开作用域时把并发名额还回去；上游没答上来时把额度也退回去。
struct InFlight {
    usage: Arc<Mutex<HashMap<TenantId, Usage>>>,
    devices: Arc<Mutex<HashMap<i64, DeviceUsage>>>,
    tenant: TenantId,
    device: i64,
    refunded: bool,
}

impl InFlight {
    /// 上游没答上来（超时、5xx、连不上）：这一次不该算进额度。
    fn refund(&mut self) {
        if self.refunded {
            return;
        }
        self.refunded = true;
        if let Some(usage) = self
            .usage
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&self.tenant)
        {
            usage.count = usage.count.saturating_sub(1);
        }
        if let Some(device) = self
            .devices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&self.device)
        {
            device.count = device.count.saturating_sub(1);
        }
    }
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
        if let Some(device) = self
            .devices
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(&self.device)
        {
            device.in_flight = device.in_flight.saturating_sub(1);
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
    // 设备 id 是库里的自增整数，直接按原值计限额（不再截断成 32 位）
    let device = dev.device_id;
    // 旧协议的零表示沿用全局值，新策略下零明确禁用。查库失败不能退回免费调用。
    let mut conn = match state.pool.acquire().await {
        Ok(c) => c,
        Err(_) => return json_err(StatusCode::SERVICE_UNAVAILABLE, "无法核对 AI 权益"),
    };
    let tier_limit = match crate::membership::effective_limits_in(
        &mut conn,
        dev.tenant,
        chrono::Utc::now().timestamp(),
    )
    .await
    {
        Ok(limits) => limits.ai_daily_limit.clamp(0, i64::from(u32::MAX)) as u32,
        Err(_) => return json_err(StatusCode::SERVICE_UNAVAILABLE, "无法核对 AI 权益"),
    };
    if tier_limit == 0 && crate::trial::enabled_in(&mut conn).await.unwrap_or(true) {
        return json_err(
            StatusCode::FORBIDDEN,
            "当前账号没有云端 AI 额度，可使用本地配置或开通会员",
        );
    }
    drop(conn);
    let limit = upstream.effective_limit(tier_limit);
    let mut permit = match upstream.admit_with(dev.tenant, device, limit) {
        Ok(permit) => permit,
        Err(Refusal::DailyLimit) => {
            let msg = format!(
                "这个账号今天的 AI 额度已用完（每天 {} 次），明天再来",
                limit
            );
            if upstream.should_audit(dev.tenant, "limit") {
                let _ =
                    audit::record(&state.pool, Some(dev.tenant), &actor, "ai.limit", &msg).await;
            }
            return json_err(StatusCode::TOO_MANY_REQUESTS, &msg);
        }
        Err(Refusal::DeviceLimit) => {
            let msg =
                format!("这台设备今天的 AI 额度已用完（每天 {DEVICE_DAILY_LIMIT} 次），明天再来");
            if upstream.should_audit(dev.tenant, "limit") {
                let _ =
                    audit::record(&state.pool, Some(dev.tenant), &actor, "ai.limit", &msg).await;
            }
            return json_err(StatusCode::TOO_MANY_REQUESTS, &msg);
        }
        Err(Refusal::TooFast) => {
            return json_err(StatusCode::TOO_MANY_REQUESTS, "说得太快了，稍等一下再发");
        }
        Err(Refusal::Busy) => {
            return json_err(
                StatusCode::TOO_MANY_REQUESTS,
                "这个账号的 AI 请求太多，请稍后再试",
            );
        }
    };

    let started = Instant::now();
    if request.get("stream").and_then(Value::as_bool) == Some(true) {
        return match relay_stream(upstream, request).await {
            Streamed::Live(response) => {
                tracing::info!(
                    "AI 转发（流式）：账号 {} 设备 {} 上游 200，{} 毫秒",
                    dev.tenant.0,
                    dev.device_id,
                    started.elapsed().as_millis()
                );
                let stream = redacted_sse(upstream.clone(), response, permit);
                sse_response(stream, upstream, dev.tenant, limit)
            }
            Streamed::Buffered(relayed) => {
                finish_buffered(
                    &state,
                    dev.tenant,
                    &actor,
                    upstream,
                    &mut permit,
                    relayed,
                    started,
                    limit,
                )
                .await
            }
        };
    }
    let relayed = relay(upstream, request).await;
    finish_buffered(
        &state,
        dev.tenant,
        &actor,
        upstream,
        &mut permit,
        relayed,
        started,
        limit,
    )
    .await
}

/// 非流式（以及流式请求被上游拒掉/忽略后拿到的整份应答）的收尾：
/// 记日志、按失败情形退回额度、写审计，并把额度响应头带给桌面端。
#[allow(clippy::too_many_arguments)]
async fn finish_buffered(
    state: &AppState,
    tenant: TenantId,
    actor: &str,
    upstream: &Upstream,
    permit: &mut InFlight,
    relayed: Relayed,
    started: Instant,
    limit: u32,
) -> Response {
    tracing::info!(
        "AI 转发：账号 {} 上游 {} → HTTP {}，{} 毫秒",
        tenant.0,
        relayed.upstream,
        relayed.status.as_u16(),
        started.elapsed().as_millis()
    );
    // 上游没答上来：这一次不算额度，桌面端重试也不会被白白扣掉
    if relayed.upstream == 0 || relayed.upstream >= 500 {
        permit.refund();
    }
    if relayed.status.is_server_error() && upstream.should_audit(tenant, "failure") {
        let detail = if relayed.upstream == 0 {
            "没有应答".to_string()
        } else {
            format!("上游 HTTP {}", relayed.upstream)
        };
        let _ = audit::record(&state.pool, Some(tenant), actor, "ai.relay_failed", &detail).await;
    }
    let mut response = json_response(relayed.status, relayed.body);
    apply_quota_headers(&mut response, upstream, tenant, limit);
    response
}

/// 给成功应答加上今日额度头。不限额度时只带上限 0，不带剩余数。
/// `limit` 是这次生效的每日上限（会员档位优先，其次全局默认）。
fn apply_quota_headers(response: &mut Response, upstream: &Upstream, tenant: TenantId, limit: u32) {
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&limit.to_string()) {
        headers.insert(HeaderName::from_static(AI_LIMIT_HEADER), value);
    }
    if let Some(remaining) = upstream.remaining_with(tenant, limit) {
        if let Ok(value) = HeaderValue::from_str(&remaining.to_string()) {
            headers.insert(HeaderName::from_static(AI_REMAINING_HEADER), value);
        }
    }
}

fn sse_response(
    stream: impl Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static,
    upstream: &Upstream,
    tenant: TenantId,
    limit: u32,
) -> Response {
    let mut response = Response::new(Body::from_stream(stream));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream; charset=utf-8"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    headers.insert(
        HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    apply_quota_headers(&mut response, upstream, tenant, limit);
    response
}

enum Streamed {
    /// 上游回了 SSE：逐块转发给桌面端
    Live(reqwest::Response),
    /// 上游没按流式回（或直接失败）：整份应答照普通路径处理
    Buffered(Relayed),
}

/// 发起流式转发。只有上游真的回了 `text/event-stream` 才走流式；
/// 其余（错误码、忽略 stream 字段而返回整份 JSON）都交给 [`classify`]。
async fn relay_stream(upstream: &Upstream, request: Value) -> Streamed {
    let sent = upstream
        .http
        .post(&upstream.endpoint)
        .bearer_auth(upstream.key.0.as_str())
        .json(&request)
        .send()
        .await;
    let response = match sent {
        Ok(response) => response,
        Err(e) if e.is_timeout() => {
            return Streamed::Buffered(gateway(
                StatusCode::GATEWAY_TIMEOUT,
                "模型服务响应超时，请稍后再试",
            ));
        }
        Err(e) => {
            tracing::warn!("AI 转发：请求没有发到上游：{}", transport_error(&e));
            return Streamed::Buffered(gateway(
                StatusCode::BAD_GATEWAY,
                "模型服务暂时不可用，请稍后再试",
            ));
        }
    };
    let status = response.status().as_u16();
    if response
        .content_length()
        .is_some_and(|len| len > MAX_STREAM_BYTES as u64)
    {
        tracing::warn!("AI 转发：上游流式应答过大，已丢弃");
        return Streamed::Buffered(gateway(StatusCode::BAD_GATEWAY, "模型服务返回的内容过大"));
    }
    let is_sse = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.to_ascii_lowercase().contains("text/event-stream"));
    if (200..300).contains(&status) && is_sse {
        return Streamed::Live(response);
    }
    let body = response.text().await.unwrap_or_default();
    if body.len() > MAX_STREAM_BYTES {
        return Streamed::Buffered(gateway(StatusCode::BAD_GATEWAY, "模型服务返回的内容过大"));
    }
    Streamed::Buffered(classify(upstream, status, body))
}

/// 把上游 SSE 按行转给桌面端：每行输出前做一次密钥脱敏，并限制总字节数。
/// 在途凭据跟着流走，流没结束时并发名额不还；流结束（含中途断开）时一起释放。
fn redacted_sse(
    upstream: Upstream,
    response: reqwest::Response,
    permit: InFlight,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static {
    struct State {
        upstream: Upstream,
        response: reqwest::Response,
        pending: Vec<u8>,
        seen: usize,
        done: bool,
        _permit: InFlight,
    }
    let state = State {
        upstream,
        response,
        pending: Vec::new(),
        seen: 0,
        done: false,
        _permit: permit,
    };
    futures_util::stream::unfold(state, |mut st| async move {
        loop {
            if let Some(pos) = st.pending.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = st.pending.drain(..=pos).collect();
                let text = String::from_utf8_lossy(&line).into_owned();
                let safe = st.upstream.redact(text);
                return Some((Ok(Bytes::from(safe)), st));
            }
            if st.done {
                if st.pending.is_empty() {
                    return None;
                }
                let rest = std::mem::take(&mut st.pending);
                let text = String::from_utf8_lossy(&rest).into_owned();
                let safe = st.upstream.redact(text);
                return Some((Ok(Bytes::from(safe)), st));
            }
            match st.response.chunk().await {
                Ok(Some(chunk)) => {
                    st.seen += chunk.len();
                    if st.seen > MAX_STREAM_BYTES {
                        st.done = true;
                        return Some((Err(std::io::Error::other("模型服务返回的内容过大")), st));
                    }
                    st.pending.extend_from_slice(&chunk);
                }
                Ok(None) => st.done = true,
                Err(e) => {
                    st.done = true;
                    if st.pending.is_empty() {
                        let why = format!("上游流式中断：{}", transport_error(&e));
                        return Some((Err(std::io::Error::other(why)), st));
                    }
                }
            }
        }
    })
}

struct Relayed {
    status: StatusCode,
    /// 上游的状态码；没连上时是 0
    upstream: u16,
    body: String,
}

/// 把桌面端的请求整成要发给上游的那一份：只放行约定的几个字段，模型名一律用服务器配置的。
fn forward_body(input: Value, model: &str) -> Result<Value, String> {
    let streaming = input
        .get("stream")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let Some(messages) = input.get("messages").filter(|value| value.is_array()) else {
        return Err("缺少 messages".into());
    };
    let Some(items) = messages.as_array().filter(|items| !items.is_empty()) else {
        return Err("messages 不能为空".into());
    };
    let mut chars = 0usize;
    for (index, message) in items.iter().enumerate() {
        let known = message
            .get("role")
            .and_then(Value::as_str)
            .is_some_and(|role| matches!(role, "system" | "user" | "assistant" | "tool"));
        if !known {
            return Err(format!("第 {} 条消息的 role 不合法", index + 1));
        }
        chars += message_chars(message);
    }
    // tools 只放行标准 function 定义，并计入长度上限（以前原样透传，异常结构会白耗上游额度）
    let tools = match input.get("tools") {
        None => None,
        Some(value) => {
            let items = value
                .as_array()
                .ok_or_else(|| "tools 必须是数组".to_string())?;
            if items.len() > MAX_TOOLS {
                return Err(format!("tools 最多 {MAX_TOOLS} 个"));
            }
            for (index, tool) in items.iter().enumerate() {
                if !valid_tool(tool) {
                    return Err(format!("第 {} 个工具定义不合法", index + 1));
                }
                chars += tool.to_string().chars().count();
            }
            Some(value.clone())
        }
    };
    let tool_choice = match input.get("tool_choice") {
        None => None,
        Some(value) if valid_tool_choice(value) => Some(value.clone()),
        Some(_) => return Err("tool_choice 不合法".into()),
    };
    if chars > MAX_PROMPT_CHARS {
        return Err(format!(
            "这次对话太长了（{chars} 字，上限 {MAX_PROMPT_CHARS} 字），请新开一个对话"
        ));
    }
    let mut out = json!({ "model": model, "messages": messages, "stream": streaming });
    if let Some(tools) = tools {
        out["tools"] = tools;
    }
    if let Some(choice) = tool_choice {
        out["tool_choice"] = choice;
    }
    if let Some(max_tokens) = input.get("max_tokens").and_then(Value::as_u64) {
        out["max_tokens"] = json!(max_tokens.min(MAX_TOKENS_CAP));
    }
    if let Some(temperature) = input.get("temperature").and_then(Value::as_f64) {
        out["temperature"] = json!(temperature.clamp(0.0, 2.0));
    }
    Ok(out)
}

/// 只接受标准的 OpenAI function 工具定义：`{"type":"function","function":{"name":"..."}}`。
fn valid_tool(tool: &Value) -> bool {
    let Some(obj) = tool.as_object() else {
        return false;
    };
    if obj.get("type").and_then(Value::as_str) != Some("function") {
        return false;
    }
    let Some(function) = obj.get("function").and_then(Value::as_object) else {
        return false;
    };
    function
        .get("name")
        .and_then(Value::as_str)
        .is_some_and(|name| !name.trim().is_empty() && name.chars().count() <= 64)
}

/// `tool_choice` 只放行 `auto` / `none` / `required` 或指定某个 function。
fn valid_tool_choice(value: &Value) -> bool {
    match value {
        Value::String(s) => matches!(s.as_str(), "auto" | "none" | "required"),
        Value::Object(_) => {
            value.get("type").and_then(Value::as_str) == Some("function")
                && value
                    .pointer("/function/name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| !name.trim().is_empty())
        }
        _ => false,
    }
}

/// 按常见形态再兜底一次密钥脱敏：`Bearer xxx` 与 `sk-...` 令牌。
fn scrub_secret_patterns(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"sk-") {
            let end = scan_token_end(bytes, i + 3);
            if end - i >= 12 {
                out.push_str("[已隐去]");
                i = end;
                continue;
            }
        }
        if bytes[i..].len() >= 7 && bytes[i..i + 7].eq_ignore_ascii_case(b"bearer ") {
            let start = i + 7;
            // 已经脱敏过的占位符不再重复处理（否则 "[已隐去]" 会被截成 "[已隐去" 多出一个括号）
            if bytes.get(start) != Some(&b'[') {
                let end = scan_token_end(bytes, start);
                if end > start {
                    out.push_str("Bearer [已隐去]");
                    i = end;
                    continue;
                }
            }
        }
        let ch = text[i..].chars().next().unwrap_or_default();
        if ch == '\0' {
            break;
        }
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// 令牌字符的结束位置：遇到空白或 JSON / 标点分隔符就停。
fn scan_token_end(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len()
        && !bytes[i].is_ascii_whitespace()
        && !matches!(
            bytes[i],
            b'"' | b'\'' | b',' | b'}' | b']' | b')' | b'<' | b'\\'
        )
    {
        i += 1;
    }
    i
}

/// 一条消息里放了多少字：正文按字符算，工具参数按序列化后的长度估。
fn message_chars(message: &Value) -> usize {
    let text = |key: &str| -> usize {
        message
            .get(key)
            .and_then(Value::as_str)
            .map_or(0, |value| value.chars().count())
    };
    text("content")
        + message
            .get("tool_calls")
            .map_or(0, |calls| calls.to_string().chars().count())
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
            // 先看长度再读：异常的应答不该把 1.9 GB 的机器拖垮
            if response
                .content_length()
                .is_some_and(|len| len > MAX_REPLY_BYTES as u64)
            {
                tracing::warn!("AI 转发：上游应答过大，已丢弃");
                return gateway(StatusCode::BAD_GATEWAY, "模型服务返回的内容过大");
            }
            let body = response.text().await.unwrap_or_default();
            let body = if body.len() > MAX_REPLY_BYTES {
                return gateway(StatusCode::BAD_GATEWAY, "模型服务返回的内容过大");
            } else {
                body
            };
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
            // 成功的正文也过一遍：上游偶尔会在正文里回显请求头
            body: upstream.redact(body),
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
    use futures_util::StreamExt;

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

    fn admit(up: &Upstream, tenant: TenantId, device: i64) -> Result<InFlight, Refusal> {
        up.admit(tenant, device)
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
            bad(json!({"messages": [{"role": "robot", "content": "hi"}], "stream": true})),
            "第 1 条消息的 role 不合法"
        );
        // 没有 tools 就不带这个字段
        let out = forward_body(
            json!({"messages": [{"role": "user", "content": "hi"}]}),
            "m",
        )
        .unwrap();
        assert!(out.get("tools").is_none());
        assert!(out.get("max_tokens").is_none());
        // 一次塞进太多字：挡住，让桌面端新开对话
        let huge = "字".repeat(MAX_PROMPT_CHARS + 1);
        let err = forward_body(
            json!({"messages": [{"role": "user", "content": huge}]}),
            "m",
        )
        .unwrap_err();
        assert!(err.contains("太长了"), "{err}");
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
        // 成功的正文也过一遍脱敏：上游偶尔会回显请求头
        let echoed = classify(&upstream, 200, format!(r#"{{"id":"{KEY}"}}"#));
        assert!(!echoed.body.contains(KEY), "{}", echoed.body);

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
    fn stream_flag_is_forwarded_and_quota_headers_report_remaining() {
        let out = forward_body(
            json!({"messages": [{"role": "user", "content": "hi"}], "stream": true}),
            "m",
        )
        .unwrap();
        assert_eq!(out["stream"], true);

        let limited = upstream(2);
        let tenant = TenantId(9);
        assert_eq!(limited.remaining(tenant), Some(2));
        let _first = admit(&limited, tenant, 1).unwrap();
        assert_eq!(limited.remaining(tenant), Some(1));
        let mut response = json_response(StatusCode::OK, "{}".into());
        apply_quota_headers(&mut response, &limited, tenant, limited.daily_limit());
        assert_eq!(response.headers().get(AI_LIMIT_HEADER).unwrap(), "2");
        assert_eq!(response.headers().get(AI_REMAINING_HEADER).unwrap(), "1");

        // 不限额度：上限写 0，不带剩余数
        let unlimited = upstream(0);
        assert_eq!(unlimited.remaining(tenant), None);
        let mut response = json_response(StatusCode::OK, "{}".into());
        apply_quota_headers(&mut response, &unlimited, tenant, unlimited.daily_limit());
        assert_eq!(response.headers().get(AI_LIMIT_HEADER).unwrap(), "0");
        assert!(response.headers().get(AI_REMAINING_HEADER).is_none());
    }

    #[test]
    fn tier_limit_overrides_the_global_daily_limit_and_headers_follow_it() {
        // 全局兜底 300：档位给了 800（Max）就按 800 算，剩余次数与响应头都以档位为准
        let up = upstream(300);
        assert_eq!(up.effective_limit(800), 800);
        // 档位没给（统一开关关闭时 Free 为 0）：回落全局默认
        assert_eq!(up.effective_limit(0), 300);
        let tenant = TenantId(11);
        assert_eq!(up.effective_limit(30), 30);
        let _permit = up.admit_with(tenant, 1, 30).unwrap();
        let mut response = json_response(StatusCode::OK, "{}".into());
        apply_quota_headers(&mut response, &up, tenant, 30);
        assert_eq!(response.headers().get(AI_LIMIT_HEADER).unwrap(), "30");
        assert_eq!(response.headers().get(AI_REMAINING_HEADER).unwrap(), "29");
        assert_eq!(up.remaining_with(tenant, 30), Some(29));
        // 另一档位（Pro 400）同一账号看到的是自己的上限
        assert_eq!(up.remaining_with(tenant, 400), Some(399));
        // 30 次用完之后按 30 挡下，不因全局 300 放行
        // （每台设备 30 秒内最多 8 条，这里分摊到不同设备上，只测账号额度）
        for device in 2..=30 {
            drop(up.admit_with(tenant, device, 30).unwrap());
        }
        assert!(matches!(
            up.admit_with(tenant, 40, 30),
            Err(Refusal::DailyLimit)
        ));
    }

    #[tokio::test]
    async fn streaming_relay_forwards_sse_lines_and_redacts_the_key() {
        let app = Router::new().route(
            "/v1/chat/completions",
            post(|Json(_body): Json<Value>| async move {
                (
                    [(header::CONTENT_TYPE, "text/event-stream")],
                    format!(
                        "data: {{\"choices\":[{{\"delta\":{{\"content\":\"hi {KEY}\"}}}}]}}\n\ndata: [DONE]\n\n"
                    ),
                )
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let upstream = Upstream::new(
            &format!("http://{addr}/v1"),
            KEY.into(),
            "m",
            5,
            Duration::from_secs(10),
        )
        .unwrap();
        let permit = admit(&upstream, TenantId(1), 1).unwrap();
        let response = upstream
            .http
            .post(&upstream.endpoint)
            .bearer_auth(KEY)
            .json(&json!({"messages": [], "stream": true}))
            .send()
            .await
            .unwrap();
        let mut stream = Box::pin(redacted_sse(upstream.clone(), response, permit));
        let mut text = String::new();
        while let Some(chunk) = stream.next().await {
            text.push_str(std::str::from_utf8(&chunk.unwrap()).unwrap());
        }
        assert!(text.contains("data:"), "{text}");
        assert!(text.contains("[DONE]"), "{text}");
        assert!(text.contains("[已隐去]"), "{text}");
        assert!(!text.contains(KEY), "{text}");
    }

    #[test]
    fn quota_counts_per_account_per_day_and_releases_concurrency_on_drop() {
        let upstream = upstream(2);
        let tenant = TenantId(7);
        let other = TenantId(8);
        let first = admit(&upstream, tenant, 1).unwrap();
        let second = admit(&upstream, tenant, 2).unwrap();
        assert!(matches!(
            admit(&upstream, tenant, 3),
            Err(Refusal::DailyLimit)
        ));
        // 别的账号各有各的额度
        let _other = admit(&upstream, other, 3).unwrap();

        // 名额随作用域归还：额度满了，但并发名额已经还回去了
        drop(first);
        drop(second);
        let usage = upstream.usage.lock().unwrap();
        assert_eq!(usage[&tenant].in_flight, 0);
        assert_eq!(usage[&tenant].count, 2);
        assert_eq!(usage[&other].in_flight, 1);
    }

    /// 上游没答上来（超时、5xx、连不上）时，这一次不算额度。
    #[test]
    fn a_failed_relay_gives_the_quota_back() {
        let upstream = upstream(1);
        let tenant = TenantId(3);
        {
            let mut permit = admit(&upstream, tenant, 1).unwrap();
            assert_eq!(upstream.usage.lock().unwrap()[&tenant].count, 1);
            permit.refund();
        }
        assert_eq!(upstream.usage.lock().unwrap()[&tenant].count, 0);
        assert_eq!(upstream.devices.lock().unwrap()[&1].count, 0);
        // 归还之后还能再发
        let _again = admit(&upstream, tenant, 1).unwrap();
    }

    #[test]
    fn a_zero_limit_is_unlimited_but_concurrency_is_still_capped() {
        let upstream = upstream(0);
        let tenant = TenantId(1);
        // 每台设备只占一个名额，账号上一共四个
        let held: Vec<InFlight> = (1..=PER_TENANT_IN_FLIGHT)
            .map(|device| admit(&upstream, tenant, i64::from(device)).unwrap())
            .collect();
        assert!(matches!(
            admit(&upstream, tenant, i64::from(PER_TENANT_IN_FLIGHT) + 1),
            Err(Refusal::Busy)
        ));
        drop(held);
        assert!(admit(&upstream, tenant, 9).is_ok());
    }

    /// 同一台设备一秒发好几条、一天发太多条，都挡住：额度是给对话用的，不是给脚本刷的。
    #[test]
    fn a_device_has_its_own_gap_and_daily_cap() {
        let upstream = upstream(0);
        let tenant = TenantId(2);
        // 30 秒里连发 8 条之后就要等一等（每条的并发名额立刻还回去，只看条数）
        for _ in 0..DEVICE_RATE_BURST {
            drop(upstream.admit(tenant, 5).unwrap());
        }
        assert!(matches!(upstream.admit(tenant, 5), Err(Refusal::TooFast)));
        {
            let mut devices = upstream.devices.lock().unwrap();
            let device = devices.get_mut(&5).unwrap();
            device.count = DEVICE_DAILY_LIMIT;
            device.window = None;
        }
        assert!(matches!(
            admit(&upstream, tenant, 5),
            Err(Refusal::DeviceLimit)
        ));
    }

    /// 审计按账号节流：一小时最多一条「额度用完」，十分钟最多一条「上游故障」。
    #[test]
    fn repeated_failures_do_not_flood_the_audit() {
        let upstream = upstream(10);
        let tenant = TenantId(4);
        assert!(upstream.should_audit(tenant, "limit"));
        assert!(!upstream.should_audit(tenant, "limit"));
        assert!(upstream.should_audit(tenant, "failure"));
        assert!(!upstream.should_audit(tenant, "failure"));
        // 别的账号各算各的
        assert!(upstream.should_audit(TenantId(5), "limit"));
    }

    /// 本机地址按 URL 的主机名判断：`127.0.0.1.evil.com` 前缀像本机，其实是别人的服务器。
    #[test]
    fn tools_and_tool_choice_are_shape_checked_and_counted() {
        let ok = json!({
            "messages": [{"role": "user", "content": "hi"}],
            "tools": [{"type": "function", "function": {"name": "task__list"}}],
            "tool_choice": "auto",
        });
        assert!(forward_body(ok, "m").is_ok());
        let bad_tools = json!({"messages": [{"role": "user", "content": "hi"}], "tools": "nope"});
        assert_eq!(
            forward_body(bad_tools, "m").unwrap_err(),
            "tools 必须是数组"
        );
        let bad_shape = json!({
            "messages": [{"role": "user", "content": "hi"}],
            "tools": [{"type": "function"}],
        });
        assert!(
            forward_body(bad_shape, "m")
                .unwrap_err()
                .contains("第 1 个工具定义不合法")
        );
        let bad_choice = json!({
            "messages": [{"role": "user", "content": "hi"}],
            "tool_choice": "always",
        });
        assert_eq!(
            forward_body(bad_choice, "m").unwrap_err(),
            "tool_choice 不合法"
        );
        // 工具定义本身也计入长度上限：超大 description 会被挡住
        let huge = json!({
            "messages": [{"role": "user", "content": "hi"}],
            "tools": [{"type": "function", "function": {"name": "t", "description": "字".repeat(MAX_PROMPT_CHARS)}}],
        });
        assert!(forward_body(huge, "m").unwrap_err().contains("太长了"));
    }

    #[test]
    fn redact_also_scrubs_bearer_and_sk_tokens() {
        let upstream = upstream(0);
        let out = upstream.redact(
            "bad key sk-other-1234567890 and Authorization: Bearer abc.def-123 done".into(),
        );
        assert!(!out.contains("sk-other"), "{out}");
        assert!(!out.contains("abc.def-123"), "{out}");
        assert!(out.contains("[已隐去]"), "{out}");
        assert!(out.ends_with(" done"), "{out}");
    }

    #[test]
    fn loopback_is_judged_by_host_not_by_prefix() {
        assert!(is_loopback("http://127.0.0.1:8080/v1"));
        assert!(is_loopback("http://localhost:11434"));
        assert!(is_loopback("http://[::1]:8080"));
        assert!(!is_loopback("http://127.0.0.1.evil.com/v1"));
        assert!(!is_loopback("http://localhost.evil.com"));
        assert!(!is_loopback("https://localhost:8080"));
        assert!(!is_loopback("不是地址"));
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
