//! AI 管家（盒仔玥玥）的本机运行时。
//!
//! 模型只负责理解、追问和解释；实际动作一律经这里登记的工具执行，并复用现有的
//! 命令内核（`*_core`），不为 AI 另建一套任务、调度和日志逻辑。
//!
//! - [`registry`]：工具目录。名称、参数 Schema、风险与确认策略。
//! - [`context`]：发给模型的脱敏上下文，以及给界面的结果投影。
//! - [`model`]：OpenAI 兼容的模型适配，密钥只在发请求时取用。
//! - [`local_rules`]：模型不可用时的本地规则。
//! - [`runtime`]：一轮对话、计划、确认、执行与回读。
//! - [`audit`]：写操作的审计记录。
//! - [`settings`]：模型设置与密钥存储。
//!
//! 类型与前端 `src/api/agent.ts` 一一对应，字段统一 camelCase。

pub mod audit;
pub mod checkin_plan;
pub mod context;
pub mod local_rules;
pub mod model;
pub mod operations;
pub mod registry;
pub mod runtime;
pub mod settings;
mod types;

pub use runtime::AgentState;
pub use types::{
    AgentPlan, AgentProgress, AgentStep, AgentTurn, Outcome, TaskCreateArgs, TaskPlanArgs,
};

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) mod test_support {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use axum::http::StatusCode;
    use axum::{Json, Router, extract::State, routing::post};
    use serde_json::{Value, json};

    /// 测试构建里的系统凭据库是进程内的一张表：动到同一把模型密钥的测试必须串行，
    /// 否则一个测试刚删掉密钥，另一个测试的模式判定就跟着变。
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    pub fn serial() -> std::sync::MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 假模型服务：按脚本依次回复，记下每个请求体；可以模拟「不认 tools 参数」的服务。
    pub struct Fake {
        replies: Vec<Value>,
        status: StatusCode,
        reject_tools: bool,
        seen: Mutex<Vec<Value>>,
        calls: AtomicUsize,
    }

    impl Fake {
        /// 收到的请求体，按先后顺序。
        pub fn bodies(&self) -> Vec<String> {
            self.seen
                .lock()
                .unwrap()
                .iter()
                .map(|body| body.to_string())
                .collect()
        }
    }

    /// 假服务跑在自己的线程和运行时里，调用方保持普通同步代码——阻塞客户端
    /// 不能在异步运行时里创建。
    pub fn fake_model(
        replies: Vec<Value>,
        status: StatusCode,
        reject_tools: bool,
    ) -> (String, Arc<Fake>) {
        let fake = Arc::new(Fake {
            replies,
            status,
            reject_tools,
            seen: Mutex::new(Vec::new()),
            calls: AtomicUsize::new(0),
        });
        let app = Router::new()
            .route(
                "/v1/chat/completions",
                post(
                    |State(fake): State<Arc<Fake>>, Json(body): Json<Value>| async move {
                        fake.seen.lock().unwrap().push(body.clone());
                        if fake.reject_tools && body.get("tools").is_some() {
                            return (
                                StatusCode::BAD_REQUEST,
                                Json(json!({"error": {"message": "Unrecognized request argument supplied: tools"}})),
                            );
                        }
                        let index = fake.calls.fetch_add(1, Ordering::SeqCst);
                        let reply = fake.replies[index.min(fake.replies.len() - 1)].clone();
                        (fake.status, Json(reply))
                    },
                ),
            )
            .with_state(Arc::clone(&fake));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                tx.send(listener.local_addr().unwrap().to_string()).unwrap();
                axum::serve(listener, app).await.unwrap();
            });
        });
        (format!("http://{}/v1", rx.recv().unwrap()), fake)
    }

    /// 一次原生形态的工具调用。
    pub fn tool_call(name: &str, arguments: Value) -> Value {
        json!({
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "call-1",
                        "type": "function",
                        "function": { "name": name, "arguments": arguments.to_string() }
                    }]
                }
            }]
        })
    }

    /// 一句文字回答。
    pub fn say(text: &str) -> Value {
        json!({ "choices": [{ "message": { "role": "assistant", "content": text } }] })
    }

    /// 假云端：`/api/meta` 按给定的内容回答；转发接口按脚本回复，并记下每个请求的
    /// Authorization 头和请求体——「带的是设备令牌、不是模型密钥」只有在这一层才验得了。
    pub struct FakeCloud {
        meta: Value,
        replies: Vec<Value>,
        status: StatusCode,
        seen: Mutex<Vec<(Option<String>, Value)>>,
        calls: AtomicUsize,
        meta_hits: AtomicUsize,
    }

    impl FakeCloud {
        /// 转发接口收到的请求：(Authorization 头, 请求体)，按先后顺序。
        pub fn relayed(&self) -> Vec<(Option<String>, String)> {
            self.seen
                .lock()
                .unwrap()
                .iter()
                .map(|(auth, body)| (auth.clone(), body.to_string()))
                .collect()
        }

        /// `/api/meta` 被问了几次。
        pub fn meta_hits(&self) -> usize {
            self.meta_hits.load(Ordering::SeqCst)
        }
    }

    /// 云端说它愿意转发模型请求：模型名和每日额度。
    pub fn offers_ai() -> Value {
        json!({
            "service": "timerbox-cloud",
            "version": "0.9.0",
            "api_version": 1,
            "snapshot_schema": 4,
            "registration": "invite",
            "ai": { "model": "cloud-model", "dailyLimit": 300 },
        })
    }

    /// 旧版本（或没配上游密钥）的云端：没有 `ai` 字段。
    pub fn meta_without_ai() -> Value {
        let mut meta = offers_ai();
        meta.as_object_mut().unwrap().remove("ai");
        meta
    }

    pub fn fake_cloud(
        meta: Value,
        replies: Vec<Value>,
        status: StatusCode,
    ) -> (String, Arc<FakeCloud>) {
        let fake = Arc::new(FakeCloud {
            meta,
            replies,
            status,
            seen: Mutex::new(Vec::new()),
            calls: AtomicUsize::new(0),
            meta_hits: AtomicUsize::new(0),
        });
        let app = Router::new()
            .route(
                "/api/meta",
                axum::routing::get(|State(fake): State<Arc<FakeCloud>>| async move {
                    fake.meta_hits.fetch_add(1, Ordering::SeqCst);
                    Json(fake.meta.clone())
                }),
            )
            .route(
                "/api/device/ai/chat/completions",
                post(
                    |State(fake): State<Arc<FakeCloud>>,
                     headers: axum::http::HeaderMap,
                     Json(body): Json<Value>| async move {
                        let auth = headers
                            .get(axum::http::header::AUTHORIZATION)
                            .and_then(|value| value.to_str().ok())
                            .map(str::to_string);
                        fake.seen.lock().unwrap().push((auth, body.clone()));
                        let index = fake.calls.fetch_add(1, Ordering::SeqCst);
                        let reply = fake.replies[index.min(fake.replies.len() - 1)].clone();
                        (fake.status, Json(reply))
                    },
                ),
            )
            .with_state(Arc::clone(&fake));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            rt.block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                tx.send(listener.local_addr().unwrap().to_string()).unwrap();
                axum::serve(listener, app).await.unwrap();
            });
        });
        (format!("http://{}", rx.recv().unwrap()), fake)
    }
}
