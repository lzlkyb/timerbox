//! 云端 HTTP 客户端：只在同步线程与命令里用，全部阻塞调用。
//!
//! 不发 Cookie 头、不跟随重定向；设备接口只带设备令牌。唯一的例外是上传凭据
//! （[`CloudClient::put_credential`]）：站点会话或 Zepp 账号密码作为请求体发给云端，
//! 由云端加密保存 —— 请求体不记日志、不出现在任何返回值里（见 `creds`）。

use reqwest::redirect::Policy;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::net::FallbackClient;

mod admin;
mod membership;
pub use admin::*;
pub use membership::*;

const TIMEOUT: Duration = Duration::from_secs(15);
/// 拉云端执行记录时一页要多少条。服务器上限 200；一次要满，离线期间攒下的结果
/// 几轮就能补齐。
const RUNS_PAGE: u16 = 200;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Meta {
    pub service: String,
    pub version: String,
    pub api_version: u32,
    #[serde(default)]
    pub snapshot_schema: u32,
    #[serde(default)]
    pub agentrouter_claim: bool,
    /// 云端是否支持 MiniMax Code 后台签到。旧服务端没有这个字段，按不支持处理。
    #[serde(default)]
    pub minimax: bool,
    /// 云端是否支持魔搭 ModelScope 后台签到。旧服务端没有这个字段，按不支持处理。
    #[serde(default)]
    pub modelscope: bool,
    pub registration: String,
    /// 云端是否开放自助注册。露给前端决定要不要显示「注册新账号」；
    /// 旧服务端没有这个字段，按未开放处理。
    #[serde(default)]
    pub register_open: bool,
    /// 云端是否支持会员中心（旧服务端没有这个字段，按不支持处理）。
    #[serde(default)]
    pub membership: bool,
    /// 会员开关当前状态（方案 §3.1）：决定免费额度口径与注册赠礼说明；
    /// 旧服务端没有此字段，按关闭处理（沿用旧免费额度 10 个任务）。
    #[serde(default)]
    pub membership_enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial: Option<serde_json::Value>,
    /// 云端自带的模型服务：AI 管家的模型请求可以交给它转发，用户不必自己配密钥。
    /// 旧服务端或没配上游密钥的云端没有这个字段，按不支持处理。
    #[serde(default)]
    pub ai: Option<CloudAi>,
    pub revision: Option<String>,
    pub built_at: Option<String>,
}

/// 套餐配额超限（方案 §8/§9.2）：服务端返回的结构化错误，桌面端据此给出
/// 「管理名额 / 升级会员 / 继续本地执行」的引导，而不是只弹一句报错。
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct QuotaError {
    pub code: String,
    pub error: String,
    pub used: i64,
    pub limit: i64,
    pub required_tier: String,
}

impl QuotaError {
    pub fn from_value(v: &Value) -> Option<Self> {
        let code = v["code"].as_str().unwrap_or("");
        if !matches!(
            code,
            "cloud_task_limit_reached" | "cloud_account_limit_reached" | "quota_check_failed"
        ) {
            return None;
        }
        Some(QuotaError {
            code: code.to_string(),
            error: v["error"].as_str().unwrap_or("").to_string(),
            used: v["used"].as_i64().unwrap_or(0),
            limit: v["limit"].as_i64().unwrap_or(0),
            required_tier: v["required_tier"].as_str().unwrap_or("").to_string(),
        })
    }
}

/// `/api/meta` 里的 `ai`：云端愿意转发模型请求，以及它用的是哪个模型、每天限多少次。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAi {
    pub model: String,
    /// 每个账号每天能转发多少次请求；0 表示不限
    pub daily_limit: u32,
}

/// 云端 AI 应答头里的今日额度。旧云端没有这两个头时是 `None`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CloudQuota {
    /// 每个账号每天的请求上限；0 表示不限
    pub limit: u32,
    /// 今天还剩多少次；不限额度时是 `None`
    pub remaining: Option<u32>,
}

/// 一次透传请求的应答：状态码、额度头和没动过的正文。
pub struct RawReply {
    pub status: u16,
    pub body: String,
    pub quota: Option<CloudQuota>,
}

/// 流式透传打开的应答：状态码和额度头先读出来，正文由调用方逐块读取。
pub struct RawStream {
    pub status: u16,
    pub quota: Option<CloudQuota>,
    pub response: reqwest::blocking::Response,
}

/// 从云端应答头读今日额度。没有 `x-ai-daily-limit` 就当作旧云端、不显示额度。
fn quota_from_headers(headers: &reqwest::header::HeaderMap) -> Option<CloudQuota> {
    let limit = headers
        .get("x-ai-daily-limit")?
        .to_str()
        .ok()?
        .trim()
        .parse::<u32>()
        .ok()?;
    let remaining = headers
        .get("x-ai-remaining")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u32>().ok());
    Some(CloudQuota { limit, remaining })
}

#[derive(Debug, PartialEq, Eq)]
pub enum PostError {
    Timeout,
    Network(String),
}

#[derive(Debug, Clone, Deserialize)]
pub struct Paired {
    pub token: String,
    pub device_id: i64,
    pub email: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AppSession {
    pub token: String,
    pub email: String,
    pub is_admin: bool,
    /// 注册时云端附带的注册赠礼信息（方案 §3.8）；登录 / 重置密码与旧服务端没有此字段。
    #[serde(default)]
    pub register_gift: Option<Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AppDevice {
    pub token: String,
    pub device_id: i64,
    pub email: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CloudTrigger {
    pub status: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Command {
    pub id: String,
    pub task: String,
}

pub struct CloudClient {
    base: String,
    token: String,
    http: FallbackClient,
    /// 带着令牌请求却被云端拒了：它已经不认这台电脑。见 [`CloudClient::revoked`]。
    revoked: AtomicBool,
}

impl CloudClient {
    pub fn new(origin: &str, token: &str) -> Result<Self, String> {
        Self::with_timeout(origin, token, TIMEOUT)
    }

    /// 模型请求比同步慢得多：AI 管家按它自己的超时设置另建一个客户端。
    pub fn with_timeout(origin: &str, token: &str, timeout: Duration) -> Result<Self, String> {
        let http = FallbackClient::blocking(|b| {
            b.timeout(timeout)
                .redirect(Policy::none())
                .user_agent(concat!(
                    "TimerBox/",
                    env!("CARGO_PKG_VERSION"),
                    " (cloud sync)"
                ))
        })
        .map_err(|e| format!("初始化 HTTP 客户端失败: {e}"))?;
        Ok(Self {
            base: origin.trim_end_matches('/').to_string(),
            token: token.to_string(),
            http,
            revoked: AtomicBool::new(false),
        })
    }

    /// 云端已经不认这台电脑的令牌：设备在网页上被吊销，或者账号被停用、被注销。
    ///
    /// 只认「带着令牌、被 401 拒绝、且回的是云端自己的错误形状（JSON 带 `error`）」。
    /// 反向代理或网关的 401 通常是网页或纯文本，那是环境问题，过一会儿可能就好了；
    /// 误判成吊销会让任务白白改回本地、配对也被清掉。
    pub fn revoked(&self) -> bool {
        self.revoked.load(Ordering::Relaxed)
    }

    pub fn meta(&self) -> Result<Meta, String> {
        let v = self.get("/api/meta")?;
        if v["service"] == "timerbox-cloud" && v["api_version"].is_null() {
            return Err("云端缺少 API 版本，无法确认兼容性".into());
        }
        serde_json::from_value(v).map_err(|e| format!("服务端返回的版本信息不对: {e}"))
    }

    // 旧服务不能确认停跑。必须在上传和暂停本机任务前发现协议不兼容。
    pub fn require_handoff(&self) -> Result<(), String> {
        let meta = self.meta()?;
        if meta.service != "timerbox-cloud" || meta.api_version != 1 || meta.snapshot_schema < 2 {
            return Err("云端暂不支持任务交接，请先升级云端服务".into());
        }
        Ok(())
    }

    /// 配对不需要令牌，所以用不带令牌的实例调用。
    pub fn pair(&self, code: &str, name: &str) -> Result<Paired, String> {
        let v = self.post("/api/device/pair", &json!({"code": code, "name": name}))?;
        serde_json::from_value(v).map_err(|e| format!("配对响应不对: {e}"))
    }

    pub fn app_login(&self, email: &str, password: &str) -> Result<AppSession, String> {
        let v = self.post(
            "/api/app/login",
            &json!({"email": email, "password": password}),
        )?;
        serde_json::from_value(v).map_err(|e| format!("登录响应不正确: {e}"))
    }

    /// 请求发送注册验证码。返回服务器给的提示语（不泄露邮箱是否已注册）。
    pub fn app_register_code(&self, email: &str) -> Result<String, String> {
        let v = self.post("/api/app/register/code", &json!({"email": email}))?;
        Ok(v["message"]
            .as_str()
            .unwrap_or("如果这个邮箱可以注册，验证码已经发出，10 分钟内有效。")
            .to_string())
    }

    /// 用邮箱验证码注册并建个人会话。云端建号后返回的令牌与登录同形。
    pub fn app_register(
        &self,
        email: &str,
        code: &str,
        password: &str,
        password_confirm: &str,
        terms: bool,
    ) -> Result<AppSession, String> {
        self.app_register_with_referral(email, code, password, password_confirm, terms, "")
    }

    /// 带推荐码的注册（方案 §3.11）：`referral_code` 为空时不发送该字段，
    /// 旧服务端按普通注册处理；无效推荐码由服务端忽略，不阻止注册。
    pub fn app_register_with_referral(
        &self,
        email: &str,
        code: &str,
        password: &str,
        password_confirm: &str,
        terms: bool,
        referral_code: &str,
    ) -> Result<AppSession, String> {
        let mut body = json!({
            "email": email,
            "code": code,
            "password": password,
            "password_confirm": password_confirm,
            "terms": terms,
        });
        let referral = referral_code.trim();
        if !referral.is_empty() {
            body["referral_code"] = json!(referral);
        }
        let v = self.post("/api/app/register", &body)?;
        serde_json::from_value(v).map_err(|e| format!("注册响应不正确: {e}"))
    }

    /// 请求向账号邮箱发送找回密码验证码。
    pub fn app_password_code(&self, email: &str) -> Result<String, String> {
        let v = self.post("/api/app/password/code", &json!({"email": email}))?;
        Ok(v["message"]
            .as_str()
            .unwrap_or("如果这个邮箱已注册，验证码已经发出，10 分钟内有效。没收到请检查垃圾邮件。")
            .to_string())
    }

    /// 用邮箱验证码重置密码。成功返回新会话，与登录同形。
    pub fn app_password_reset(
        &self,
        email: &str,
        code: &str,
        password: &str,
    ) -> Result<AppSession, String> {
        let v = self.post(
            "/api/app/password/reset",
            &json!({
                "email": email,
                "code": code,
                "password": password,
            }),
        )?;
        serde_json::from_value(v).map_err(|e| format!("重置密码响应不正确: {e}"))
    }

    pub fn app_register_device(&self, name: &str) -> Result<AppDevice, String> {
        let v = self.post("/api/app/devices", &json!({"name": name}))?;
        serde_json::from_value(v).map_err(|e| format!("设备连接响应不正确: {e}"))
    }

    pub fn app_logout(&self) -> Result<(), String> {
        self.post("/api/app/logout", &json!({}))?;
        Ok(())
    }

    pub fn app_dashboard(&self) -> Result<Value, String> {
        self.get("/api/app/dashboard")
    }

    /// 确认忽略云端异常（执行记录 / 云端作业）。旧服务端没有该路由时返回错误，
    /// 由调用方决定是否退回本地忽略。
    pub fn app_ack_issues(&self, items: &Value) -> Result<Value, String> {
        self.post("/api/app/issues/ack", &json!({ "items": items }))
    }

    pub fn app_trigger_task(&self, device_id: i64, task_id: &str) -> Result<Value, String> {
        self.post(
            &format!(
                "/api/app/devices/{}/tasks/{}/trigger",
                device_id,
                path_segment(task_id)
            ),
            &json!({}),
        )
    }

    pub fn trigger_cloud_task(&self, task_id: &str) -> Result<CloudTrigger, String> {
        let v = self.post(
            &format!("/api/device/tasks/{}/trigger", path_segment(task_id)),
            &json!({}),
        )?;
        serde_json::from_value(v).map_err(|e| format!("云端执行响应不正确: {e}"))
    }

    pub fn snapshot(&self, snapshot: &Value) -> Result<Value, String> {
        self.post("/api/device/snapshot", snapshot)
    }

    /// 快照被拒且是套餐配额超限（`cloud_task_limit_reached` / `cloud_account_limit_reached`）时，
    /// 返回结构化配额信息；其他错误返回 None。服务端在 4xx JSON 里带 `code/used/limit/required_tier`。
    pub fn snapshot_quota_error(&self, snapshot: &Value) -> Option<QuotaError> {
        let url = format!("{}{}", self.base, "/api/device/snapshot");
        let resp = self
            .http
            .send(|client| {
                let mut req = client
                    .post(&url)
                    .header("x-timerbox-quota-preview", "1")
                    .json(snapshot);
                if !self.token.is_empty() {
                    req = req.bearer_auth(&self.token);
                }
                req
            })
            .ok()?;
        let status = resp.status();
        if status.is_success() {
            return None;
        }
        let text = resp.text().ok()?;
        let value: Value = serde_json::from_str(&text).ok()?;
        if status.as_u16() == 401 {
            self.revoked.store(true, Ordering::Relaxed);
        }
        QuotaError::from_value(&value)
    }

    pub fn heartbeat(&self) -> Result<Vec<Command>, String> {
        let v = self.post("/api/device/heartbeat", &json!({}))?;
        serde_json::from_value(v["commands"].clone()).map_err(|e| format!("心跳响应不对: {e}"))
    }

    pub fn ack(&self, id: &str, status: &str, detail: &str) -> Result<(), String> {
        self.post(
            &format!("/api/device/commands/{id}"),
            &json!({"status": status, "detail": detail}),
        )?;
        Ok(())
    }

    /// 上传（或替换）一份凭据，返回服务器给的元数据：用途、主体、标签、指纹。
    ///
    /// `body` 是 `{kind, subject, label, origin, payload}`，`payload` 里是明文。
    /// 调用方用完即弃；这个方法不记日志，返回值里也不带回任何明文。
    /// 元数据里的指纹是服务器对明文算的摘要，调用方不要把它写进日志（见 `creds::upload`）。
    pub fn put_credential(&self, body: Value) -> Result<Value, String> {
        self.post("/api/device/credentials", &body)
    }

    /// 删除一份凭据，服务器上的密文随即消失。本来就不存在也算成功 ——
    /// 要的是「不在了」，重复删除不该报错。
    pub fn delete_credential(&self, kind: &str, subject: &str) -> Result<(), String> {
        let path = format!(
            "/api/device/credentials/{}/{}",
            path_segment(kind),
            path_segment(subject)
        );
        self.delete(&path).map(|_| ())
    }

    /// 取回本设备那份凭据的明文。
    ///
    /// 只在「任务从云端切回本机」时用。上游续期会轮换令牌（星驰的 `refresh_token`
    /// 一用即作废），云端跑过之后服务器上那份才是有效的，本机那份已经废了 ——
    /// 不取回来，切回本机第一次签到就 401，用户会以为授权丢了。
    ///
    /// 云端只对**本设备**、**后台签到类**凭据开这个口子，其它一律 404/403。
    pub fn read_credential(&self, kind: &str, subject: &str) -> Result<Value, String> {
        let path = format!(
            "/api/device/credentials/{}/{}",
            path_segment(kind),
            path_segment(subject)
        );
        let v = self.get(&path)?;
        v.get("payload")
            .cloned()
            .filter(Value::is_object)
            .ok_or_else(|| "云端返回的凭据缺少内容".into())
    }

    /// 云端执行的结果：`created_at` 晚于 `since`（Unix 秒）的运行，从旧到新、
    /// 一页最多 200 条。攒得比一页多时，游标挪到这批的最后一条，下一轮接着取。
    /// 每项是 `{id, task_local_id, outcome, created_at}`，不带任何凭据。
    pub fn cloud_runs(&self, since: i64) -> Result<Vec<Value>, String> {
        let v = self.get(&format!("/api/device/runs?since={since}&limit={RUNS_PAGE}"))?;
        // 不是数组说明服务器不是预期的形状：按「没有新记录」处理，下一轮再看
        Ok(v.as_array().cloned().unwrap_or_default())
    }

    /// 取 `(since, before]` 之间的历史执行记录（含真实原因），按时间从旧到新，自动翻页。
    ///
    /// 只给一次性回填用：升级前的旧日志落成了套话，这里把服务端的 `detail` 取回来。
    /// 单页满了就回看一秒接着取（同一秒里可能有好几条，页边界切在同一秒会漏），
    /// 按 id 去重；回看不前进了就停，防止同一秒里多到一页装不下时死循环。
    pub fn cloud_runs_between(&self, since: i64, before: i64) -> Result<Vec<Value>, String> {
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut cursor = since;
        loop {
            let page = self.cloud_runs(cursor)?;
            let full = page.len() >= usize::from(RUNS_PAGE);
            let mut max_at = cursor;
            let mut added = 0;
            for run in page {
                let at = run["created_at"].as_i64().unwrap_or(0);
                if at > before {
                    continue;
                }
                if let Some(id) = run["id"].as_str()
                    && seen.insert(id.to_string())
                {
                    out.push(run);
                    added += 1;
                }
                if at > max_at {
                    max_at = at;
                }
            }
            let next = (max_at - 1).max(since);
            if !full || added == 0 || next <= cursor {
                break;
            }
            cursor = next;
        }
        Ok(out)
    }

    fn get(&self, path: &str) -> Result<Value, String> {
        self.send(reqwest::Method::GET, path, None)
    }

    fn post(&self, path: &str, body: &Value) -> Result<Value, String> {
        self.send(reqwest::Method::POST, path, Some(body))
    }

    fn delete(&self, path: &str) -> Result<Value, String> {
        self.send(reqwest::Method::DELETE, path, None)
    }

    /// 所有请求的唯一出口：直连失败（连接没建立）且系统有代理时，`FallbackClient`
    /// 会用系统代理重建请求再试一次。请求未发到云端，重试不会造成重复写入。
    fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, String> {
        let url = format!("{}{}", self.base, path);
        let resp = self
            .http
            .send(|client| {
                let mut req = client.request(method.clone(), &url);
                if let Some(body) = body {
                    req = req.json(body);
                }
                if !self.token.is_empty() {
                    req = req.bearer_auth(&self.token);
                }
                req
            })
            .map_err(request_error)?;
        self.parse(resp)
    }

    /// 发一份 JSON，原样拿回状态码和正文。给「转发给第三方」的接口用（AI 管家的
    /// 模型请求）：那边的应答形状由上游决定，不能按云端自己的约定解析成 `Value`。
    /// 「令牌已失效」的判定和其它请求一致，见 [`CloudClient::revoked`]。
    pub fn post_raw(&self, path: &str, body: &Value) -> Result<RawReply, PostError> {
        let url = format!("{}{}", self.base, path);
        let transport = |e: reqwest::Error| {
            if e.is_timeout() {
                PostError::Timeout
            } else {
                PostError::Network(request_error(e))
            }
        };
        let resp = self
            .http
            .send(|client| {
                let mut req = client.post(&url);
                if !self.token.is_empty() {
                    req = req.bearer_auth(&self.token);
                }
                req.json(body)
            })
            .map_err(transport)?;
        let status = resp.status();
        let quota = quota_from_headers(resp.headers());
        let text = resp.text().map_err(transport)?;
        if status.as_u16() == 401
            && !self.token.is_empty()
            && serde_json::from_str::<Value>(&text).is_ok_and(|v| v["error"].is_string())
        {
            self.revoked.store(true, Ordering::Relaxed);
        }
        Ok(RawReply {
            status: status.as_u16(),
            body: text,
            quota,
        })
    }

    /// 发一份 JSON 并拿回可逐块读取的应答，给云端 AI 的流式转发用。
    /// 非 2xx 时正文仍是 JSON 错误说明，由调用方按普通失败读取并交给 [`cloud_failure`] 那套判断。
    pub fn post_stream(&self, path: &str, body: &Value) -> Result<RawStream, PostError> {
        let url = format!("{}{}", self.base, path);
        let transport = |e: reqwest::Error| {
            if e.is_timeout() {
                PostError::Timeout
            } else {
                PostError::Network(request_error(e))
            }
        };
        let resp = self
            .http
            .send(|client| {
                let mut req = client.post(&url);
                if !self.token.is_empty() {
                    req = req.bearer_auth(&self.token);
                }
                req.json(body)
            })
            .map_err(transport)?;
        let status = resp.status().as_u16();
        let quota = quota_from_headers(resp.headers());
        if status == 401 && !self.token.is_empty() {
            self.revoked.store(true, Ordering::Relaxed);
        }
        Ok(RawStream {
            status,
            quota,
            response: resp,
        })
    }

    /// 不成功的应答：原因原样交回去（服务器给了 `error` 就用它）。
    /// 顺带认出「令牌已失效」，见 [`CloudClient::revoked`]。
    fn parse(&self, resp: reqwest::blocking::Response) -> Result<Value, String> {
        let status = resp.status();
        let text = resp.text().unwrap_or_default();
        let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if !status.is_success() {
            if status.as_u16() == 401 && !self.token.is_empty() && value["error"].is_string() {
                self.revoked.store(true, Ordering::Relaxed);
            }
            let msg = value["error"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| format!("云端返回 HTTP {}", status.as_u16()));
            return Err(msg);
        }
        Ok(value)
    }
}

/// 放进 URL 路径的一段。凭据主体是连接 id 或 `default`，本来只有字母数字与连字符；
/// 转义是防御性的 —— 万一混进 `/`、`?`、`#`，也不能让它改变路径的结构。
fn path_segment(s: &str) -> String {
    /// URL 的「非保留字符」，转义时原样保留
    const UNRESERVED: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~');
    percent_encoding::utf8_percent_encode(s, UNRESERVED).to_string()
}

fn request_error(e: reqwest::Error) -> String {
    if e.is_timeout() {
        "连接云端超时".into()
    } else if e.is_connect() {
        "连不上云端，请检查地址与网络".into()
    } else {
        format!("请求云端失败: {e}")
    }
}

#[cfg(test)]
mod tests;
