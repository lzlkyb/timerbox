//! OpenAI 兼容的模型适配。
//!
//! 请求有两条路：直连用户自己的模型服务，密钥只在发请求的那一刻从系统凭据库取用并
//! 放进 Authorization 头——不进配置、不进日志、不进返回值；或者交给已配对的云端转发，
//! 带的是设备令牌，上游密钥从头到尾只在服务器上。两条路的请求和应答形状一样，
//! 下面的解析不用区分。请求都走带系统代理回退的客户端，和云端同步同一套网络策略。
//!
//! 工具调用有两种形态：服务端支持 OpenAI `tools` 时用原生 function calling；
//! 不支持时把工具目录写进系统提示，让模型输出 `{"tool","args"}` JSON。
//! 两种形态在这里归一成同一个返回，运行时不用关心服务端是哪一种。

use std::fmt;
use std::io::{BufRead, BufReader};
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};

use super::settings::{AiSettings, KEY_ID, KEY_SERVICE};
use super::types::AgentQuota;
use crate::cloud::client::{CloudClient, CloudQuota, PostError};
use crate::net::FallbackClient;
use crate::vault;

const USER_AGENT: &str = concat!("TimerBox/", env!("CARGO_PKG_VERSION"), " (ai)");
/// 服务端错误正文最多留这么多字给用户看。
const MAX_ERROR_CHARS: usize = 200;

/// 模型服务的 API Key。没有 `Display`，想拿明文只能显式调用 [`ApiKey::expose`]，
/// 而 `Debug` 输出是掩码——这样它被顺手打进日志或塞进返回值时也带不出内容。
#[derive(Clone)]
pub struct ApiKey(String);

impl ApiKey {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into().trim().to_string())
    }

    /// 从系统凭据库读。没配置过返回 `Ok(None)`。
    pub fn load() -> Result<Option<Self>, String> {
        Ok(vault::get(KEY_SERVICE, KEY_ID)?.map(Self::new))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 唯一能拿到明文的入口，只该在建请求头时调用。
    fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiKey(****)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelError {
    Timeout,
    /// HTTP 状态和服务端给的错误摘要
    Http(u16, String),
    /// 经云端转发时的失败。请求本身的问题（上游的 400）不走这里，仍是 `Http`
    Cloud(CloudFailure),
    BadStructure(String),
    Network(String),
}

/// 云端转发这条路的失败，各有一句给用户看的话。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloudFailure {
    /// 云端版本过旧，没有转发接口
    Outdated,
    /// 云端不再认这台电脑的令牌
    Rejected,
    /// 云端给了说明：额度用完、上游不可用，或者根本连不上
    Other(String),
}

impl CloudFailure {
    fn user_message(&self) -> String {
        match self {
            Self::Outdated => "云端版本过旧，没有提供 AI 服务，请升级云端".into(),
            Self::Rejected => "云端不再认这台电脑的令牌，请重新配对".into(),
            Self::Other(text) => text.clone(),
        }
    }
}

impl ModelError {
    /// 给用户看的原因。
    pub fn user_message(&self) -> String {
        match self {
            Self::Timeout => "模型没有在限定时间内回应".into(),
            Self::Http(401, _) | Self::Http(403, _) => {
                "模型服务拒绝了密钥，请在设置里检查 API Key".into()
            }
            Self::Http(429, _) => "模型服务限流了，请稍后再试".into(),
            Self::Http(status, detail) if detail.is_empty() => {
                format!("模型服务返回 HTTP {status}")
            }
            Self::Http(status, detail) => format!("模型服务返回 HTTP {status}：{detail}"),
            Self::Cloud(failure) => failure.user_message(),
            Self::BadStructure(_) => "模型返回的内容不是约定的结构".into(),
            Self::Network(e) => format!("连不上模型服务：{e}"),
        }
    }

    /// 云端说这个账号今天的额度用完了：今天不必再发。
    pub fn quota_exhausted(&self) -> bool {
        matches!(self, Self::Cloud(CloudFailure::Other(text)) if text.contains("额度"))
    }

    /// 云端说没有这个接口：缓存的「云端支持 AI」已经不作数，调用方该清掉它。
    pub fn cloud_is_outdated(&self) -> bool {
        matches!(self, Self::Cloud(CloudFailure::Outdated))
    }

    /// 服务端是不是在拒绝请求本身（多半是 `tools` 这类参数它不认）。
    /// 鉴权、限流和超时不算：那是配置或网络的问题，换形态重试没有意义。
    /// 这只是初筛——400 的原因很多，要不要改用 JSON 形态得再用 [`ModelClient::supports_tools`] 探实。
    pub fn rejects_request(&self) -> bool {
        matches!(self, Self::Http(status, _) if (400..=422).contains(status) && !matches!(status, 401 | 403 | 429))
    }

    /// 400 是不是「上下文太长」。这类错误裁掉历史就能过，不该当成服务端不认 `tools`。
    pub fn context_too_long(&self) -> bool {
        let Self::Http(status, detail) = self else {
            return false;
        };
        if !(400..=422).contains(status) || matches!(status, 401 | 403 | 429) {
            return false;
        }
        let detail = detail.to_lowercase();
        [
            "context length",
            "context_length",
            "maximum context",
            "context window",
            "too many tokens",
            "prompt is too long",
            "reduce the length",
            "上下文长",
            "内容过长",
        ]
        .iter()
        .any(|needle| detail.contains(needle))
    }

    /// 这一次失败值不值得再试一次：超时、连不上、限流和服务端 5xx 都是一阵子的事。
    /// 4xx 里除了 429 都是请求本身的问题，重发只会得到同样的回答。
    /// 额度用完也不再试：再发一次只会再被拒一次。
    fn transient(&self) -> bool {
        match self {
            Self::Timeout | Self::Network(_) => true,
            Self::Http(status, _) => {
                *status == 429 || (500..600).contains(status) && *status != 501
            }
            Self::Cloud(CloudFailure::Other(text)) => !text.contains("额度"),
            Self::Cloud(_) => false,
            Self::BadStructure(_) => false,
        }
    }
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Timeout => f.write_str("模型请求超时"),
            Self::Http(status, detail) if detail.is_empty() => {
                write!(f, "模型服务返回 HTTP {status}")
            }
            Self::Http(status, detail) => write!(f, "模型服务返回 HTTP {status}：{detail}"),
            Self::Cloud(failure) => f.write_str(&failure.user_message()),
            Self::BadStructure(why) => write!(f, "模型返回的结构不对：{why}"),
            Self::Network(e) => write!(f, "连不上模型服务：{e}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCall {
    pub id: String,
    /// 模型接口那边的函数名（`task__list`），由运行时换回工具名
    pub name: String,
    pub arguments: Value,
}

/// 回传给服务端时的结构：`{"id","type":"function","function":{"name","arguments"}}`。
/// 不能直接序列化成扁平的 `ToolCall`——假服务不校验，真实服务会按接口定义拒掉。
#[derive(Serialize)]
struct WireToolCall<'a> {
    id: &'a str,
    #[serde(rename = "type")]
    kind: &'static str,
    function: WireFunction<'a>,
}

#[derive(Serialize)]
struct WireFunction<'a> {
    name: &'a str,
    /// 接口要求参数是一段 JSON 文本
    arguments: String,
}

impl Serialize for ToolCall {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        WireToolCall {
            id: &self.id,
            kind: "function",
            function: WireFunction {
                name: &self.name,
                // 参数不是对象（模型给了 parsing 不了的东西）时回传空对象：
                // 这一次调用已经被拒绝，拒绝原因在后面的工具结果里
                arguments: if self.arguments.is_object() {
                    self.arguments.to_string()
                } else {
                    "{}".into()
                },
            },
        }
        .serialize(serializer)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "role", rename_all = "lowercase")]
pub enum ChatMessage {
    System {
        content: String,
    },
    User {
        content: String,
    },
    Assistant {
        content: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<ToolCall>,
    },
    Tool {
        tool_call_id: String,
        content: String,
    },
}

#[derive(Debug, Clone, Default)]
pub struct ChatRequest {
    pub messages: Vec<ChatMessage>,
    /// OpenAI `tools` 格式的函数定义；JSON 形态下为空
    pub tools: Vec<Value>,
    pub max_tokens: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChatResponse {
    pub content: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    /// 走云端转发时云端在应答头里带回的今日额度；直连时为空
    pub quota: Option<AgentQuota>,
}

pub struct ModelClient {
    route: Route,
    model: String,
    /// 不能出现在任何给用户的文字里的秘密：用户自己的模型密钥，或者设备令牌
    secrets: Vec<String>,
}

/// 请求发往哪里。
enum Route {
    /// 直连用户自己的模型服务，带用户的密钥
    Direct {
        endpoint: String,
        key: ApiKey,
        http: FallbackClient,
    },
    /// 经已配对的云端转发，带设备令牌。上游密钥只在服务器上，这里从来没有过
    Cloud(CloudClient),
}

/// 云端转发模型请求的接口。请求和应答都是 OpenAI 兼容的形状。
const CLOUD_AI_CHAT: &str = "/api/device/ai/chat/completions";

/// 一次请求拿回来的东西：状态码、没动过的正文和可能的额度头。两条路在这里汇合。
struct Reply {
    status: u16,
    body: String,
    quota: Option<AgentQuota>,
}

fn quota_of(quota: CloudQuota) -> AgentQuota {
    AgentQuota {
        limit: quota.limit,
        remaining: quota.remaining,
    }
}

fn is_event_stream(headers: &reqwest::header::HeaderMap) -> bool {
    headers
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.to_ascii_lowercase().contains("text/event-stream"))
}

impl ModelClient {
    /// 按设置建客户端，直连用户自己的模型服务。
    pub fn open(settings: &AiSettings, key: ApiKey) -> Result<Self, ModelError> {
        Self::new(
            &settings.base_url,
            &settings.model,
            key,
            Self::timeout_of(settings),
        )
    }

    /// 经已配对的云端转发。模型名用云端宣告的那个——服务器一律会换成它。
    /// 客户端的超时由调用方按设置建好：云端那边还要再去问上游，得多留一点。
    pub fn open_cloud(cloud: CloudClient, device_token: String, model: &str) -> Self {
        Self {
            route: Route::Cloud(cloud),
            model: model.trim().to_string(),
            secrets: vec![device_token],
        }
    }

    pub fn new(
        base_url: &str,
        model: &str,
        key: ApiKey,
        timeout: Duration,
    ) -> Result<Self, ModelError> {
        // 带着密钥的请求不跟随跳转：跳到哪、谁接住都不受控
        let http = FallbackClient::blocking(|builder| {
            builder
                .timeout(timeout)
                .redirect(reqwest::redirect::Policy::none())
                .user_agent(USER_AGENT)
        })
        .map_err(|e| ModelError::Network(e.to_string()))?;
        Ok(Self {
            route: Route::Direct {
                endpoint: format!("{}/chat/completions", base_url.trim_end_matches('/')),
                key: key.clone(),
                http,
            },
            model: model.trim().to_string(),
            secrets: vec![key.expose().to_string()],
        })
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    /// 超时夹在 5–120 秒：再短模型来不及回，再长用户以为卡死。
    fn timeout_of(settings: &AiSettings) -> Duration {
        Duration::from_secs(settings.timeout_secs.clamp(5, 120))
    }

    /// 发一次对话请求。必须在阻塞线程上调用（不能在异步运行时里建阻塞客户端）。
    /// 一阵子就过去的失败（超时、连不上、限流、5xx）自动再试一次：用户按一次发送，
    /// 不该因为一次网络抖动就退回本地规则。
    pub fn complete(&self, request: &ChatRequest) -> Result<ChatResponse, ModelError> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            match self.complete_once(request) {
                Ok(response) => return Ok(response),
                Err(error) if error.transient() && attempt < 2 => {
                    log::info!("AI 管家：模型请求失败（{error}），稍后重试一次");
                    std::thread::sleep(Duration::from_millis(400));
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn request_body(&self, request: &ChatRequest, stream: bool) -> Value {
        let mut body = json!({
            "model": self.model,
            "messages": request.messages,
            "stream": stream,
            "temperature": 0.2,
        });
        if !request.tools.is_empty() {
            body["tools"] = json!(request.tools);
            body["tool_choice"] = json!("auto");
        }
        if let Some(max_tokens) = request.max_tokens {
            body["max_tokens"] = json!(max_tokens);
        }
        body
    }

    fn checked_parse(
        &self,
        body: &str,
        quota: Option<AgentQuota>,
    ) -> Result<ChatResponse, ModelError> {
        parse_response(body)
            .map(|mut response| {
                response.quota = quota;
                response
            })
            .map_err(|error| match error {
                // 解析失败的原因里可能带着正文片段
                ModelError::BadStructure(why) => ModelError::BadStructure(self.redact(why)),
                other => other,
            })
    }

    fn complete_once(&self, request: &ChatRequest) -> Result<ChatResponse, ModelError> {
        let body = self.request_body(request, false);
        let reply = match &self.route {
            Route::Direct {
                endpoint,
                key,
                http,
            } => {
                let response = http
                    .send(|client| client.post(endpoint).bearer_auth(key.expose()).json(&body))
                    .map_err(send_error)?;
                let status = response.status().as_u16();
                // 正文读到一半断了：是超时或网络的问题，不是服务端回了奇怪的结构
                let text = response.text().map_err(send_error)?;
                Reply {
                    status,
                    body: text,
                    quota: None,
                }
            }
            Route::Cloud(cloud) => match cloud.post_raw(CLOUD_AI_CHAT, &body) {
                Ok(reply) => Reply {
                    status: reply.status,
                    body: reply.body,
                    quota: reply.quota.map(quota_of),
                },
                Err(PostError::Timeout) => return Err(ModelError::Timeout),
                Err(PostError::Network(e)) => {
                    return Err(ModelError::Cloud(CloudFailure::Other(format!(
                        "连不上云端（{e}）"
                    ))));
                }
            },
        };
        if !(200..300).contains(&reply.status) {
            let detail = self.redact(error_summary(&reply.body));
            return Err(match &self.route {
                Route::Direct { .. } => ModelError::Http(reply.status, detail),
                Route::Cloud(_) => cloud_failure(reply.status, detail),
            });
        }
        self.checked_parse(&reply.body, reply.quota)
    }

    /// 流式发一次对话请求：模型每吐出一段文字就回调 `on_delta`，最后拼回和
    /// [`ModelClient::complete`] 一样的应答。上游不认 `stream` 字段时自动退回非流式；
    /// 还没吐出任何文字前遇到一时性失败会再试一次，已经显示出去的内容不会重来一遍。
    pub fn complete_stream(
        &self,
        request: &ChatRequest,
        on_delta: &dyn Fn(&str),
    ) -> Result<ChatResponse, ModelError> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            let mut emitted = false;
            match self.complete_stream_once(request, &mut emitted, on_delta) {
                Ok(response) => return Ok(response),
                Err(error) => {
                    // 有的服务认 tools 但不认 `stream`：退回整份请求，别把它误判成不支持工具。
                    // 只认说明里点到 stream 的 400，免得把「不认 tools」也重发一遍。
                    if error.rejects_request() && mentions_stream(&error) && !emitted {
                        return self.complete(request);
                    }
                    if error.transient() && attempt < 2 && !emitted {
                        log::info!("AI 管家：流式请求失败（{error}），稍后重试一次");
                        std::thread::sleep(Duration::from_millis(400));
                        continue;
                    }
                    return Err(error);
                }
            }
        }
    }

    fn complete_stream_once(
        &self,
        request: &ChatRequest,
        emitted: &mut bool,
        on_delta: &dyn Fn(&str),
    ) -> Result<ChatResponse, ModelError> {
        let body = self.request_body(request, true);
        match &self.route {
            Route::Direct {
                endpoint,
                key,
                http,
            } => {
                let response = http
                    .send(|client| client.post(endpoint).bearer_auth(key.expose()).json(&body))
                    .map_err(send_error)?;
                let status = response.status().as_u16();
                if !(200..300).contains(&status) {
                    let text = response.text().map_err(send_error)?;
                    let detail = self.redact(error_summary(&text));
                    return Err(ModelError::Http(status, detail));
                }
                if is_event_stream(response.headers()) {
                    read_sse(response, emitted, on_delta).map_err(|error| match error {
                        ModelError::BadStructure(why) => ModelError::BadStructure(self.redact(why)),
                        other => other,
                    })
                } else {
                    let text = response.text().map_err(send_error)?;
                    self.checked_parse(&text, None)
                }
            }
            Route::Cloud(cloud) => {
                let raw = match cloud.post_stream(CLOUD_AI_CHAT, &body) {
                    Ok(raw) => raw,
                    Err(PostError::Timeout) => return Err(ModelError::Timeout),
                    Err(PostError::Network(e)) => {
                        return Err(ModelError::Cloud(CloudFailure::Other(format!(
                            "连不上云端（{e}）"
                        ))));
                    }
                };
                let quota = raw.quota.map(quota_of);
                if !(200..300).contains(&raw.status) {
                    let body = raw
                        .response
                        .text()
                        .map_err(|e| ModelError::Network(e.without_url().to_string()))?;
                    let detail = self.redact(error_summary(&body));
                    return Err(cloud_failure(raw.status, detail));
                }
                if is_event_stream(raw.response.headers()) {
                    let mut response =
                        read_sse(raw.response, emitted, on_delta).map_err(|error| match error {
                            ModelError::BadStructure(why) => {
                                ModelError::BadStructure(self.redact(why))
                            }
                            other => other,
                        })?;
                    response.quota = quota;
                    Ok(response)
                } else {
                    let body = raw
                        .response
                        .text()
                        .map_err(|e| ModelError::Network(e.without_url().to_string()))?;
                    self.checked_parse(&body, quota)
                }
            }
        }
    }

    /// 一条极短的探测请求：只用来确认服务通不通、认不认 `tools`。
    pub(super) fn ping(&self, tools: Vec<Value>) -> Result<ChatResponse, ModelError> {
        self.complete(&ChatRequest {
            messages: vec![ChatMessage::User {
                content: "ping".into(),
            }],
            tools,
            max_tokens: Some(8),
        })
    }

    /// 服务端到底认不认 `tools`。先带着探一次，被拒再去掉探一次。
    /// `None` 表示探不出来（网络、鉴权的问题），调用方不要据此改设置。
    pub fn supports_tools(&self) -> Option<bool> {
        match self.ping(super::registry::openai_tools()) {
            Ok(_) => Some(true),
            Err(e) if e.rejects_request() => match self.ping(Vec::new()) {
                Ok(_) => Some(false),
                Err(_) => None,
            },
            Err(_) => None,
        }
    }

    /// 服务端的错误正文如果原样带回了密钥或设备令牌，换掉再往外给：
    /// 秘密不能经任何文本进入界面或日志。
    fn redact(&self, text: String) -> String {
        self.secrets
            .iter()
            .filter(|secret| secret.chars().count() >= 8)
            .fold(text, |text, secret| {
                text.replace(secret.as_str(), "[已隐去]")
            })
    }
}

/// 服务端拒绝请求时有没有明确提到 `stream` 参数。
fn mentions_stream(error: &ModelError) -> bool {
    matches!(
        error,
        ModelError::Http(_, detail)
            if detail.to_ascii_lowercase().contains("stream") || detail.contains("流式")
    )
}

/// 请求没有发到或者没有读完：超时和网络分开报，前者用户只会干等。
fn send_error(e: reqwest::Error) -> ModelError {
    if e.is_timeout() {
        ModelError::Timeout
    } else {
        ModelError::Network(e.without_url().to_string())
    }
}

/// 云端转发失败时怎么跟用户说。请求本身的问题（上游的 400）不走这里：
/// 云端把它原样透传了过来，照旧交给 [`ModelError::rejects_request`] 那套判断。
fn cloud_failure(status: u16, detail: String) -> ModelError {
    let failure = match status {
        401 | 403 => CloudFailure::Rejected,
        404 => CloudFailure::Outdated,
        400..=422 => return ModelError::Http(status, detail),
        other => CloudFailure::Other(if detail.is_empty() {
            format!("云端 AI 服务返回 HTTP {other}")
        } else {
            detail
        }),
    };
    ModelError::Cloud(failure)
}

/// 从服务端的错误正文里摘一句人话。各家格式不一，依次试常见的那几种。
fn error_summary(body: &str) -> String {
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    let message = parsed.as_ref().and_then(|value| {
        value["error"]["message"]
            .as_str()
            .or_else(|| value["error"].as_str())
            .or_else(|| value["message"].as_str())
            .or_else(|| value["detail"].as_str())
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    });
    let text = message.unwrap_or_else(|| body.trim().to_string());
    let mut clipped: String = text.chars().take(MAX_ERROR_CHARS).collect();
    if text.chars().count() > MAX_ERROR_CHARS {
        clipped.push('…');
    }
    clipped
}

/// 流式应答里正在拼的工具调用。分片可能只带 id、名字或参数的一部分。
#[derive(Default)]
struct PartialCall {
    id: String,
    name: String,
    arguments: String,
}

/// 读 OpenAI 兼容的 SSE 流：`data: {...}` 逐块拼出正文与工具调用，`data: [DONE]` 结束。
/// 第一段正文到达时把 `emitted` 标上——之后的失败不再重试或退回整份请求，避免重复显示。
fn read_sse<R: std::io::Read>(
    reader: R,
    emitted: &mut bool,
    on_delta: &dyn Fn(&str),
) -> Result<ChatResponse, ModelError> {
    let mut reader = BufReader::new(reader);
    let mut content = String::new();
    let mut calls: Vec<PartialCall> = Vec::new();
    let mut line = String::new();
    let mut saw_event = false;
    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|e| ModelError::Network(format!("读取模型流式应答失败：{e}")))?;
        if read == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        let Some(data) = trimmed.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim_start();
        if data.is_empty() {
            continue;
        }
        saw_event = true;
        if data == "[DONE]" {
            break;
        }
        let Ok(value) = serde_json::from_str::<Value>(data) else {
            continue;
        };
        if let Some(error) = value.get("error") {
            let message = error["message"]
                .as_str()
                .or_else(|| error.as_str())
                .unwrap_or("模型服务返回了错误");
            return Err(ModelError::Http(502, message.to_string()));
        }
        let Some(choice) = value["choices"].get(0) else {
            continue;
        };
        let Some(delta) = choice.get("delta").or_else(|| choice.get("message")) else {
            continue;
        };
        if let Some(text) = delta["content"].as_str()
            && !text.is_empty()
        {
            *emitted = true;
            content.push_str(text);
            on_delta(text);
        }
        if let Some(items) = delta["tool_calls"].as_array() {
            for item in items {
                let index = item["index"].as_u64().unwrap_or(0) as usize;
                if index > 64 {
                    continue;
                }
                while calls.len() <= index {
                    calls.push(PartialCall::default());
                }
                let slot = &mut calls[index];
                if let Some(id) = item["id"].as_str()
                    && !id.trim().is_empty()
                {
                    slot.id = id.trim().to_string();
                }
                if let Some(function) = item.get("function") {
                    if let Some(name) = function["name"].as_str() {
                        slot.name.push_str(name);
                    }
                    if let Some(arguments) = function["arguments"].as_str() {
                        slot.arguments.push_str(arguments);
                    }
                }
            }
        }
    }
    let tool_calls: Vec<ToolCall> = calls
        .into_iter()
        .enumerate()
        .filter_map(|(index, call)| {
            let name = call.name.trim();
            if name.is_empty() {
                return None;
            }
            Some(ToolCall {
                id: if call.id.is_empty() {
                    format!("call-{index}")
                } else {
                    call.id
                },
                name: name.to_string(),
                arguments: normalize_arguments(Value::String(call.arguments)),
            })
        })
        .collect();
    let content = if content.trim().is_empty() {
        None
    } else {
        Some(content.trim().to_string())
    };
    if content.is_none() && tool_calls.is_empty() {
        if !saw_event {
            return Err(ModelError::BadStructure(
                "响应不是约定的结构：没有读到事件流数据".into(),
            ));
        }
        return Err(ModelError::BadStructure("模型返回了空回复".into()));
    }
    Ok(ChatResponse {
        content,
        tool_calls,
        quota: None,
    })
}

#[derive(Deserialize)]
struct RawResponse {
    #[serde(default)]
    choices: Vec<RawChoice>,
}

#[derive(Deserialize)]
struct RawChoice {
    #[serde(default)]
    message: Option<RawMessage>,
}

#[derive(Deserialize)]
struct RawMessage {
    /// 有的服务回空串、有的回 `null`、有的回分段数组；只有整段文字才算内容
    #[serde(default, deserialize_with = "text_or_none")]
    content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<RawToolCall>>,
}

#[derive(Deserialize)]
struct RawToolCall {
    #[serde(default)]
    id: String,
    #[serde(default)]
    function: Option<RawFunction>,
}

#[derive(Deserialize)]
struct RawFunction {
    #[serde(default)]
    name: String,
    /// 标准是 JSON 字符串，也有服务直接回对象
    #[serde(default)]
    arguments: Value,
}

fn text_or_none<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let value = Option::<Value>::deserialize(deserializer)?;
    Ok(match value {
        Some(Value::String(text)) => Some(text),
        _ => None,
    })
}

/// 参数统一成 JSON 值：字符串就解析，解析不了的原样保留，让后面的校验报出清楚的原因。
fn normalize_arguments(arguments: Value) -> Value {
    match arguments {
        Value::String(raw) => {
            let raw = raw.trim();
            if raw.is_empty() {
                json!({})
            } else {
                serde_json::from_str(raw).unwrap_or(Value::String(raw.to_string()))
            }
        }
        Value::Null => json!({}),
        other => other,
    }
}

fn text_reply(content: Option<String>) -> ChatResponse {
    ChatResponse {
        content: content
            .map(|text| text.trim().to_string())
            .filter(|text| !text.is_empty()),
        tool_calls: Vec::new(),
        quota: None,
    }
}

/// 解析原生形态的响应。
fn parse_response(body: &str) -> Result<ChatResponse, ModelError> {
    let raw: RawResponse = serde_json::from_str(body)
        .map_err(|e| ModelError::BadStructure(format!("响应不是约定的结构：{e}")))?;
    let message = raw
        .choices
        .into_iter()
        .next()
        .and_then(|choice| choice.message)
        .ok_or_else(|| ModelError::BadStructure("模型没有返回任何回复".into()))?;
    let tool_calls: Vec<ToolCall> = message
        .tool_calls
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .filter_map(|(index, call)| {
            let function = call.function?;
            let name = function.name.trim();
            if name.is_empty() {
                return None;
            }
            Some(ToolCall {
                // 个别服务不回 id；回给它的 tool 消息要能对上，所以补一个
                id: if call.id.trim().is_empty() {
                    format!("call-{index}")
                } else {
                    call.id
                },
                name: name.to_string(),
                arguments: normalize_arguments(function.arguments),
            })
        })
        .collect();
    let response = ChatResponse {
        content: message.content,
        tool_calls,
        quota: None,
    };
    if response.content.is_none() && response.tool_calls.is_empty() {
        return Err(ModelError::BadStructure("模型返回了空回复".into()));
    }
    Ok(response)
}

/// 解析 JSON 形态的输出：`{"tool","args"}` 是一次工具调用，`{"reply"}` 是文字回答，
/// 其它情况整段都当文字。模型点了没登记的工具也原样带回，由运行时拒绝。
pub fn parse_json_plan(content: &str) -> ChatResponse {
    let text = content.trim();
    // 留作 `Value` 而不是 `Map`：`Map` 按不存在的键取值会 panic，`Value` 只会得到 null
    let object = text
        .find('{')
        .zip(text.rfind('}'))
        .filter(|(start, end)| start <= end)
        .and_then(|(start, end)| serde_json::from_str::<Value>(&text[start..=end]).ok())
        .filter(Value::is_object);
    let reply = |value: &Value| {
        value["reply"]
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    };
    let tool = |object: &Value| {
        object["tool"]
            .as_str()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
    };
    match object {
        Some(object) if tool(&object).is_some() => ChatResponse {
            content: reply(&object),
            tool_calls: vec![ToolCall {
                id: "json-0".into(),
                name: tool(&object).unwrap_or_default(),
                arguments: object
                    .get("args")
                    .cloned()
                    .map(normalize_arguments)
                    .unwrap_or_else(|| json!({})),
            }],
            quota: None,
        },
        Some(object) => text_reply(reply(&object)),
        None => text_reply(Some(content.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::registry;
    use axum::body::Body;
    use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
    use axum::response::Response;
    use axum::{Json, Router, extract::State, routing::post};
    use std::sync::{Arc, Mutex};

    /// 假模型服务：记下收到的鉴权头和请求体，按给定的方式回应。
    struct Behavior {
        status: StatusCode,
        body: Value,
        delay: Duration,
        seen: Mutex<Vec<(Option<String>, Value)>>,
    }

    async fn fake_model(
        status: StatusCode,
        body: Value,
        delay: Duration,
    ) -> (String, Arc<Behavior>) {
        let behavior = Arc::new(Behavior {
            status,
            body,
            delay,
            seen: Mutex::new(Vec::new()),
        });
        let app = Router::new()
            .route(
                "/v1/chat/completions",
                post(
                    |State(behavior): State<Arc<Behavior>>,
                     headers: HeaderMap,
                     Json(body): Json<Value>| async move {
                        behavior.seen.lock().unwrap().push((
                            headers
                                .get("authorization")
                                .and_then(|value| value.to_str().ok())
                                .map(str::to_string),
                            body,
                        ));
                        tokio::time::sleep(behavior.delay).await;
                        (behavior.status, Json(behavior.body.clone()))
                    },
                ),
            )
            .with_state(Arc::clone(&behavior));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        // 客户端在基址后拼 /chat/completions，所以基址带 /v1
        let origin = format!("http://{}/v1", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (origin, behavior)
    }

    fn tool_call_reply() -> Value {
        json!({
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": {
                            "name": "task__list",
                            "arguments": "{\"enabledOnly\": true}"
                        }
                    }]
                }
            }]
        })
    }

    fn chat(text: &str, tools: Vec<Value>) -> ChatRequest {
        ChatRequest {
            messages: vec![ChatMessage::User {
                content: text.into(),
            }],
            tools,
            max_tokens: None,
        }
    }

    /// 阻塞客户端不能在异步运行时里建，所以整个请求都放进阻塞线程池。
    async fn complete_at(
        origin: &str,
        key: &str,
        request: ChatRequest,
        timeout: Duration,
    ) -> Result<ChatResponse, ModelError> {
        let origin = origin.to_string();
        let key = key.to_string();
        tokio::task::spawn_blocking(move || {
            let client = ModelClient::new(&origin, "test-model", ApiKey::new(key), timeout)?;
            client.complete(&request)
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn native_tool_call_round_trips_with_bearer_key_and_wire_names() {
        let (origin, server) = fake_model(StatusCode::OK, tool_call_reply(), Duration::ZERO).await;
        let response = complete_at(
            &origin,
            "sk-test-key",
            chat("有哪些任务", registry::openai_tools()),
            Duration::from_secs(10),
        )
        .await
        .unwrap();
        assert_eq!(response.tool_calls[0].name, "task__list");
        assert_eq!(
            response.tool_calls[0].arguments,
            json!({"enabledOnly": true})
        );
        let seen = server.seen.lock().unwrap();
        assert_eq!(seen[0].0.as_deref(), Some("Bearer sk-test-key"));
        let names: Vec<&str> = seen[0].1["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["function"]["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"task__list"), "函数名不能带点：{names:?}");
        assert_eq!(seen[0].1["tool_choice"], "auto");
        assert_eq!(seen[0].1["stream"], false);
    }

    #[tokio::test]
    async fn rejected_key_is_reported_without_echoing_the_key() {
        let (origin, _server) = fake_model(
            StatusCode::UNAUTHORIZED,
            json!({"error": {"message": "Incorrect API key provided"}}),
            Duration::ZERO,
        )
        .await;
        let err = complete_at(
            &origin,
            "sk-secret-key",
            chat("hi", Vec::new()),
            Duration::from_secs(10),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ModelError::Http(401, _)));
        assert!(err.user_message().contains("密钥"));
        assert!(!err.to_string().contains("sk-secret-key"));
        assert!(!err.rejects_request(), "鉴权失败不是「不支持这个参数」");
    }

    #[tokio::test]
    async fn unsupported_tools_parameter_is_a_request_rejection() {
        let (origin, _server) = fake_model(
            StatusCode::BAD_REQUEST,
            json!({"error": {"message": "Unrecognized request argument supplied: tools"}}),
            Duration::ZERO,
        )
        .await;
        let err = complete_at(
            &origin,
            "k",
            chat("hi", registry::openai_tools()),
            Duration::from_secs(10),
        )
        .await
        .unwrap_err();
        assert!(err.rejects_request(), "{err}");
        assert!(
            err.to_string().contains("tools"),
            "原因里应带上服务端的话：{err}"
        );
    }

    #[tokio::test]
    async fn slow_answer_turns_into_a_timeout() {
        let (origin, _server) = fake_model(
            StatusCode::OK,
            tool_call_reply(),
            Duration::from_millis(2500),
        )
        .await;
        let err = complete_at(
            &origin,
            "k",
            chat("hi", Vec::new()),
            Duration::from_millis(300),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ModelError::Timeout), "{err:?}");
    }

    #[tokio::test]
    async fn unusable_answer_is_a_structure_error() {
        let (origin, _server) =
            fake_model(StatusCode::OK, json!({"choices": []}), Duration::ZERO).await;
        let err = complete_at(
            &origin,
            "k",
            chat("hi", Vec::new()),
            Duration::from_secs(10),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ModelError::BadStructure(_)));

        let (origin, _server) =
            fake_model(StatusCode::OK, json!("<html>502</html>"), Duration::ZERO).await;
        let err = complete_at(
            &origin,
            "k",
            chat("hi", Vec::new()),
            Duration::from_secs(10),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ModelError::BadStructure(_)), "{err:?}");
    }

    #[test]
    fn json_plan_output_is_normalized_like_a_native_tool_call() {
        let call = parse_json_plan(
            "{\"tool\":\"task.create\",\"args\":{\"accountRefs\":[\"账号1\"],\"times\":[\"09:00\"],\"weekdays\":[1]}}",
        );
        assert_eq!(call.tool_calls[0].name, "task.create");
        assert_eq!(call.tool_calls[0].arguments["times"], json!(["09:00"]));
        // 包在代码围栏里、前后带解释文字的也算
        let call = parse_json_plan(
            "好的，我来查一下：\n```json\n{\"tool\": \"run.list\", \"args\": {\"limit\": 5}}\n```\n请稍等。",
        );
        assert_eq!(call.tool_calls[0].name, "run.list");
        // 点了没登记的工具：原样带回，由运行时拒绝
        let call = parse_json_plan("{\"tool\": \"task.run\", \"args\": {}}");
        assert_eq!(call.tool_calls[0].name, "task.run");
        // 纯文字回答保持原样
        let reply = parse_json_plan("今天有 4 项启用任务。");
        assert_eq!(reply.content.as_deref(), Some("今天有 4 项启用任务。"));
        assert!(reply.tool_calls.is_empty());
        let reply = parse_json_plan("{\"reply\": \"任务计划支持按星期重复。\"}");
        assert_eq!(reply.content.as_deref(), Some("任务计划支持按星期重复。"));
        let reply = parse_json_plan("时间 {不是 JSON} 不算");
        assert!(reply.tool_calls.is_empty());
    }

    #[test]
    fn tool_calls_are_echoed_in_the_openai_shape() {
        let call = ToolCall {
            id: "call_1".into(),
            name: "task__list".into(),
            arguments: json!({"enabledOnly": true}),
        };
        assert_eq!(
            serde_json::to_value(&call).unwrap(),
            json!({
                "id": "call_1",
                "type": "function",
                "function": {"name": "task__list", "arguments": "{\"enabledOnly\":true}"}
            })
        );
        // 参数不是对象时回传空对象：这次调用已被拒绝，原因在后面的工具结果里
        let odd = ToolCall {
            id: "c".into(),
            name: "x".into(),
            arguments: json!("not json"),
        };
        assert_eq!(
            serde_json::to_value(&odd).unwrap()["function"]["arguments"],
            "{}"
        );
    }

    #[test]
    fn native_arguments_may_arrive_as_an_object_or_garbage() {
        let body = json!({
            "choices": [{
                "message": {
                    "content": "",
                    "tool_calls": [
                        {"id": "", "function": {"name": "app__status", "arguments": {}}},
                        {"id": "c2", "function": {"name": "run__list", "arguments": "not json"}}
                    ]
                }
            }]
        })
        .to_string();
        let response = parse_response(&body).unwrap();
        assert_eq!(response.tool_calls.len(), 2);
        assert_eq!(response.tool_calls[0].id, "call-0", "没有 id 时补一个");
        assert_eq!(response.tool_calls[0].arguments, json!({}));
        // 解析不了的参数原样保留：交给工具校验报出清楚的原因，而不是在这里悄悄丢掉
        assert_eq!(response.tool_calls[1].arguments, json!("not json"));
    }

    /// 400 的原因里，只有「上下文太长」这类才该裁历史重试；不认 tools 是另一回事。
    #[test]
    fn context_overflow_is_told_apart_from_other_bad_requests() {
        let too_long = ModelError::Http(
            400,
            "This model's maximum context length is 8192 tokens. please reduce the length".into(),
        );
        assert!(too_long.rejects_request());
        assert!(too_long.context_too_long());
        let tools = ModelError::Http(400, "Unrecognized request argument supplied: tools".into());
        assert!(tools.rejects_request());
        assert!(!tools.context_too_long());
        assert!(!ModelError::Http(401, "context length".into()).context_too_long());
        assert!(!ModelError::Timeout.context_too_long());
    }

    /// 一时性的失败再试一次；请求本身的问题和额度用完不再发。
    #[test]
    fn only_transient_failures_are_worth_a_retry() {
        assert!(ModelError::Timeout.transient());
        assert!(ModelError::Network("连不上".into()).transient());
        assert!(ModelError::Http(429, "限流".into()).transient());
        assert!(ModelError::Http(502, "上游".into()).transient());
        assert!(!ModelError::Http(400, "参数".into()).transient());
        assert!(!ModelError::Http(401, "密钥".into()).transient());
        assert!(!ModelError::BadStructure("空的".into()).transient());
        assert!(!ModelError::Cloud(CloudFailure::Other("额度已用完".into())).transient());
        assert!(ModelError::Cloud(CloudFailure::Other("模型服务暂时不可用".into())).transient());
    }

    #[test]
    fn sse_text_and_tool_arguments_are_accumulated_across_chunks() {
        let stream = concat!(
            "data: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"今天\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"有 3 项任务\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"task__list\",\"arguments\":\"{\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"}\"}}]}}]}\n\n",
            "data: [DONE]\n\n",
        );
        let deltas: Mutex<Vec<String>> = Mutex::new(Vec::new());
        let mut emitted = false;
        let response = read_sse(
            std::io::Cursor::new(stream.as_bytes()),
            &mut emitted,
            &|text| deltas.lock().unwrap().push(text.to_string()),
        )
        .unwrap();
        assert!(emitted);
        assert_eq!(*deltas.lock().unwrap(), vec!["今天", "有 3 项任务"]);
        assert_eq!(response.content.as_deref(), Some("今天有 3 项任务"));
        assert_eq!(response.tool_calls.len(), 1);
        assert_eq!(response.tool_calls[0].id, "call_1");
        assert_eq!(response.tool_calls[0].name, "task__list");
        assert_eq!(response.tool_calls[0].arguments, json!({}));

        // 没有事件流数据不能悄悄当成空回复
        let mut emitted = false;
        let error =
            read_sse(std::io::Cursor::new(b"".as_slice()), &mut emitted, &|_| {}).unwrap_err();
        assert!(matches!(error, ModelError::BadStructure(_)));
    }

    #[tokio::test]
    async fn streaming_request_asks_upstream_for_sse_and_forwards_deltas() {
        let seen: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&seen);
        let app = Router::new().route(
            "/v1/chat/completions",
            post(move |Json(body): Json<Value>| {
                let record = Arc::clone(&record);
                async move {
                    record.lock().unwrap().push(body);
                    (
                        StatusCode::OK,
                        [(header::CONTENT_TYPE, "text/event-stream")],
                        "data: {\"choices\":[{\"delta\":{\"content\":\"你好\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"，我在\"}}]}\n\ndata: [DONE]\n\n",
                    )
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}/v1", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let deltas: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let received = Arc::clone(&deltas);
        let response = tokio::task::spawn_blocking(move || {
            let client = ModelClient::new(
                &origin,
                "test-model",
                ApiKey::new("k"),
                Duration::from_secs(10),
            )?;
            client.complete_stream(&chat("hi", Vec::new()), &|text| {
                received.lock().unwrap().push(text.to_string())
            })
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(response.content.as_deref(), Some("你好，我在"));
        assert_eq!(*deltas.lock().unwrap(), vec!["你好", "，我在"]);
        let sent = seen.lock().unwrap();
        assert_eq!(sent[0]["stream"], true);
    }

    #[tokio::test]
    async fn cloud_reply_reads_quota_headers_for_streaming_and_whole_responses() {
        let app = Router::new().route(
            "/api/device/ai/chat/completions",
            post(|headers: HeaderMap, Json(body): Json<Value>| async move {
                let auth = headers
                    .get("authorization")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default()
                    .to_string();
                let mut response = if body["stream"] == true {
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, "text/event-stream")
                        .body(Body::from(
                            "data: {\"choices\":[{\"delta\":{\"content\":\"流式回答\"}}]}\n\ndata: [DONE]\n\n",
                        ))
                        .unwrap()
                } else {
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(
                            r#"{"choices":[{"message":{"role":"assistant","content":"整份回答"}}]}"#,
                        ))
                        .unwrap()
                };
                response.headers_mut().insert(
                    HeaderName::from_static("x-ai-daily-limit"),
                    HeaderValue::from_static("300"),
                );
                response.headers_mut().insert(
                    HeaderName::from_static("x-ai-remaining"),
                    HeaderValue::from_static("42"),
                );
                // 把收到的鉴权头塞进响应头，测试断言用
                response.headers_mut().insert(
                    HeaderName::from_static("x-seen-auth"),
                    HeaderValue::from_str(&auth).unwrap(),
                );
                response
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let result = tokio::task::spawn_blocking(move || {
            let cloud = CloudClient::new(&origin, "device-token").unwrap();
            let client = ModelClient::open_cloud(cloud, "device-token".into(), "cloud-model");
            let streamed = client.complete_stream(&chat("hi", Vec::new()), &|_| {})?;
            let whole = client.complete(&chat("hi", Vec::new()))?;
            Ok::<_, ModelError>((streamed, whole))
        })
        .await
        .unwrap()
        .unwrap();
        let expected = Some(AgentQuota {
            limit: 300,
            remaining: Some(42),
        });
        assert_eq!(result.0.content.as_deref(), Some("流式回答"));
        assert_eq!(result.0.quota, expected);
        assert_eq!(result.1.content.as_deref(), Some("整份回答"));
        assert_eq!(result.1.quota, expected);
    }

    /// 密钥不能经任何格式化途径漏出去。
    #[test]
    fn key_never_appears_in_debug_output() {
        let key = ApiKey::new("  sk-leak-me  ");
        assert!(!format!("{key:?}").contains("sk-leak-me"));
        let err = ModelError::Http(401, "Incorrect API key provided".into());
        assert!(!format!("{err:?} {err}").contains("sk-leak"));
        let request = ChatRequest {
            messages: vec![ChatMessage::User {
                content: "hi".into(),
            }],
            tools: Vec::new(),
            max_tokens: None,
        };
        assert!(!format!("{request:?}").contains("sk-leak-me"));
    }
}
