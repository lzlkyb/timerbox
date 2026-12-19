//! OpenAI 兼容的模型适配。
//!
//! 密钥只在发请求的那一刻从系统凭据库取用并放进 Authorization 头：不进配置、
//! 不进日志、不进返回值。请求走带系统代理回退的客户端，和云端同步同一套网络策略。
//!
//! 工具调用有两种形态：服务端支持 OpenAI `tools` 时用原生 function calling；
//! 不支持时把工具目录写进系统提示，让模型输出 `{"tool","args"}` JSON。
//! 两种形态在这里归一成同一个返回，运行时不用关心服务端是哪一种。

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};

use super::settings::{AiSettings, KEY_ID, KEY_SERVICE};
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
    BadStructure(String),
    Network(String),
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
            Self::BadStructure(_) => "模型返回的内容不是约定的结构".into(),
            Self::Network(e) => format!("连不上模型服务：{e}"),
        }
    }

    /// 服务端是不是在拒绝请求本身（多半是 `tools` 这类参数它不认）。
    /// 鉴权、限流和超时不算：那是配置或网络的问题，换形态重试没有意义。
    /// 这只是初筛——400 的原因很多，要不要改用 JSON 形态得再用 [`ModelClient::supports_tools`] 探实。
    pub fn rejects_request(&self) -> bool {
        matches!(self, Self::Http(status, _) if (400..=422).contains(status) && !matches!(status, 401 | 403 | 429))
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
}

pub struct ModelClient {
    endpoint: String,
    model: String,
    key: ApiKey,
    http: FallbackClient,
}

impl ModelClient {
    /// 按设置建客户端。超时夹在 5–120 秒：再短模型来不及回，再长用户以为卡死。
    pub fn open(settings: &AiSettings, key: ApiKey) -> Result<Self, ModelError> {
        Self::new(
            &settings.base_url,
            &settings.model,
            key,
            Duration::from_secs(settings.timeout_secs.clamp(5, 120)),
        )
    }

    pub fn new(
        base_url: &str,
        model: &str,
        key: ApiKey,
        timeout: Duration,
    ) -> Result<Self, ModelError> {
        let http = FallbackClient::blocking(|builder| {
            builder
                .timeout(timeout)
                // 带着密钥的请求不跟随跳转：跳到哪、谁接住都不受控
                .redirect(reqwest::redirect::Policy::none())
                .user_agent(USER_AGENT)
        })
        .map_err(|e| ModelError::Network(e.to_string()))?;
        Ok(Self {
            endpoint: format!("{}/chat/completions", base_url.trim_end_matches('/')),
            model: model.trim().to_string(),
            key,
            http,
        })
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    /// 发一次对话请求。必须在阻塞线程上调用（不能在异步运行时里建阻塞客户端）。
    pub fn complete(&self, request: &ChatRequest) -> Result<ChatResponse, ModelError> {
        let mut body = json!({
            "model": self.model,
            "messages": request.messages,
            "stream": false,
            "temperature": 0.2,
        });
        if !request.tools.is_empty() {
            body["tools"] = json!(request.tools);
            body["tool_choice"] = json!("auto");
        }
        if let Some(max_tokens) = request.max_tokens {
            body["max_tokens"] = json!(max_tokens);
        }
        let response = self
            .http
            .send(|client| {
                client
                    .post(&self.endpoint)
                    .bearer_auth(self.key.expose())
                    .json(&body)
            })
            .map_err(|e| {
                if e.is_timeout() {
                    ModelError::Timeout
                } else {
                    ModelError::Network(e.without_url().to_string())
                }
            })?;
        let status = response.status();
        let text = response.text();
        if !status.is_success() {
            let detail = text.as_deref().map(error_summary).unwrap_or_default();
            return Err(ModelError::Http(status.as_u16(), self.redact(detail)));
        }
        let text = match text {
            Ok(text) => text,
            // 正文读到一半断了：是超时或网络的问题，不是服务端回了奇怪的结构
            Err(e) if e.is_timeout() => return Err(ModelError::Timeout),
            Err(e) => return Err(ModelError::Network(e.without_url().to_string())),
        };
        parse_response(&text).map_err(|error| match error {
            // 解析失败的原因里可能带着正文片段
            ModelError::BadStructure(why) => ModelError::BadStructure(self.redact(why)),
            other => other,
        })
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

    /// 服务端的错误正文如果原样带回了密钥，换掉再往外给：密钥不能经任何文本进入界面或日志。
    fn redact(&self, text: String) -> String {
        if self.key.0.chars().count() >= 8 {
            text.replace(self.key.expose(), "[已隐去]")
        } else {
            text
        }
    }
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
        },
        Some(object) => text_reply(reply(&object)),
        None => text_reply(Some(content.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::registry;
    use axum::http::{HeaderMap, StatusCode};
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
