//! Chrome DevTools Protocol 的最小同步客户端。
//!
//! 只做适配器需要的事：发命令等响应、按会话（session）寻址。事件的处理交给
//! [`crate::checkin::browser::flow`]。
//!
//! 等待命令响应时到达的事件有两种去向：
//! - 没有提供处理器：排进队列，由随后的 [`Cdp::poll`] 取出；
//! - 提供了处理器（[`Cdp::call_with`]）：**立刻交给处理器**。
//!
//! 第二种是页面流程必须的。被守卫拦下的文档请求要等 `Fetch.continueRequest`
//! 才会继续，这期间页面主线程不应答任何命令；如果事件排着队等当前命令返回，
//! 当前命令又在等页面应答，两者就互相卡到超时。

use crate::checkin::browser::ws::{WsClient, WsError, WsMessage, split_ws_url};
use anyhow::{Result, anyhow};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct Event {
    /// 事件所属的会话；浏览器级事件为 None
    pub session_id: Option<String>,
    pub method: String,
    pub params: Value,
}

/// 等待命令响应期间到达的事件的处理器。处理器里只能用 [`Cdp::send`]（发出不等）：
/// 它是在另一条命令的等待中途被调用的。
pub type OnEvent<'a> = &'a mut dyn FnMut(&mut Cdp, Event);

pub struct Cdp {
    ws: WsClient,
    next_id: u64,
    queue: VecDeque<Event>,
    /// 已发出但还没回响应的命令，用于在出错时能报出命令名
    pending: HashMap<u64, String>,
    closed: bool,
}

enum Ingest {
    Response { id: u64, value: Value },
    Event(Event),
}

impl Cdp {
    pub fn connect(ws_url: &str, timeout: Duration) -> Result<Self> {
        let (host_port, path) = split_ws_url(ws_url)?;
        let ws = WsClient::connect(&host_port, &path, timeout)
            .map_err(|e| anyhow!("连接浏览器调试端口失败: {e}"))?;
        Ok(Self {
            ws,
            next_id: 1,
            queue: VecDeque::new(),
            pending: HashMap::new(),
            closed: false,
        })
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// 只发不等。同一会话上的命令按发送顺序执行，所以一串 fire-and-forget
    /// 之间不需要插入等待。
    pub fn send(&mut self, session: Option<&str>, method: &str, params: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let mut msg = serde_json::json!({ "id": id, "method": method, "params": params });
        if let Some(s) = session {
            msg["sessionId"] = Value::String(s.to_string());
        }
        self.pending.insert(id, method.to_string());
        if let Err(e) = self.ws.send_text(&msg.to_string()) {
            self.closed = true;
            log::warn!("CDP 发送失败（{method}）: {e}");
        }
        id
    }

    /// 发命令并等它的响应。等待期间到达的事件进入队列。
    pub fn call(
        &mut self,
        session: Option<&str>,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        self.wait(session, method, params, timeout, None)
    }

    /// 发命令并等它的响应。等待期间到达的事件立刻交给 `on_event`。
    pub fn call_with(
        &mut self,
        session: Option<&str>,
        method: &str,
        params: Value,
        timeout: Duration,
        on_event: OnEvent<'_>,
    ) -> Result<Value> {
        self.wait(session, method, params, timeout, Some(on_event))
    }

    fn wait(
        &mut self,
        session: Option<&str>,
        method: &str,
        params: Value,
        timeout: Duration,
        mut on_event: Option<OnEvent<'_>>,
    ) -> Result<Value> {
        let id = self.send(session, method, params);
        if self.closed {
            return Err(anyhow!("浏览器连接已断开"));
        }
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                self.pending.remove(&id);
                return Err(anyhow!("{method} 等待响应超时"));
            }
            match self.ws.recv(left) {
                Ok(WsMessage::Text(text)) => match self.parse(&text) {
                    Some(Ingest::Response { id: rid, value }) => {
                        let _ = self.pending.remove(&rid);
                        if rid == id {
                            return Self::result(method, value);
                        }
                        // 别的 fire-and-forget 命令的响应：出错只记日志
                        Self::log_remote_error(&value);
                    }
                    Some(Ingest::Event(ev)) => match on_event.as_mut() {
                        Some(handle) => handle(self, ev),
                        None => self.queue.push_back(ev),
                    },
                    None => {}
                },
                Ok(WsMessage::Binary(_)) => {}
                Ok(WsMessage::Close) => {
                    self.closed = true;
                    return Err(anyhow!("浏览器连接已关闭"));
                }
                Err(WsError::Timeout) => {
                    self.pending.remove(&id);
                    return Err(anyhow!("{method} 等待响应超时"));
                }
                Err(e) => {
                    self.closed = true;
                    return Err(anyhow!("浏览器连接中断（{method}）: {e}"));
                }
            }
        }
    }

    /// 取下一个事件。没有事件时最多等 `timeout`，返回 None。
    pub fn poll(&mut self, timeout: Duration) -> Option<Event> {
        if let Some(ev) = self.queue.pop_front() {
            return Some(ev);
        }
        if self.closed {
            return None;
        }
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            match self.ws.recv(left) {
                Ok(WsMessage::Text(text)) => match self.parse(&text) {
                    Some(Ingest::Response { id, value }) => {
                        let _ = self.pending.remove(&id);
                        Self::log_remote_error(&value);
                    }
                    Some(Ingest::Event(ev)) => return Some(ev),
                    None => {}
                },
                Ok(WsMessage::Binary(_)) => {}
                Ok(WsMessage::Close) => {
                    self.closed = true;
                    return None;
                }
                Err(WsError::Timeout) => return None,
                Err(e) => {
                    self.closed = true;
                    log::info!("浏览器连接结束: {e}");
                    return None;
                }
            }
        }
    }

    fn parse(&self, text: &str) -> Option<Ingest> {
        let value: Value = match serde_json::from_str(text) {
            Ok(v) => v,
            Err(e) => {
                log::warn!("收到无法解析的调试消息: {e}");
                return None;
            }
        };
        if let Some(id) = value.get("id").and_then(|v| v.as_u64()) {
            return Some(Ingest::Response { id, value });
        }
        let method = value.get("method")?.as_str()?.to_string();
        let session_id = value
            .get("sessionId")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let params = value.get("params").cloned().unwrap_or(Value::Null);
        Some(Ingest::Event(Event {
            session_id,
            method,
            params,
        }))
    }

    fn result(method: &str, value: Value) -> Result<Value> {
        if let Some(err) = value.get("error") {
            let code = err.get("code").and_then(|v| v.as_i64()).unwrap_or(0);
            let message = err
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("未知错误");
            return Err(anyhow!("{method} 失败（{code}）: {message}"));
        }
        Ok(value.get("result").cloned().unwrap_or(Value::Null))
    }

    fn log_remote_error(value: &Value) {
        if let Some(err) = value.get("error") {
            log::debug!("后台命令返回错误: {err}");
        }
    }
}
