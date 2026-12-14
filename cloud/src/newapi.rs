//! New API 站点签到：纯 HTTP，不开浏览器。
//!
//! 与桌面端同一套语义：先查状态，已签就跳过；提交拿回执；提交后结果不明只回查、不重发。
//! 字段路径可以由凭据覆盖（自定义站点），默认是 New API 的形状。

use anyhow::{Context, Result};
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, AUTHORIZATION, COOKIE, HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};
use sqlx::SqlitePool;

use crate::executor::Verdict;
use crate::http;
use crate::ledger::{self, ClaimKey, Slot};
use crate::models::TenantId;

const DEFAULT_DONE: &str = "stats.checked_in_today";
const DEFAULT_RECEIPT: &str = "quota_awarded";
const DEFAULT_CHECKIN_PATH: &str = "/api/user/checkin";
const DEFAULT_SELF_PATH: &str = "/api/user/self";
/// New API 要求请求同时带用户 id，缺了会按未登录处理
const USER_HEADER: HeaderName = HeaderName::from_static("new-api-user");

pub struct Cred {
    pub origin: String,
    pub token: Option<String>,
    pub cookie: Option<String>,
    pub user_id: i64,
    pub identity: String,
    pub done_field: String,
    pub receipt_field: String,
    pub checkin_path: String,
    pub status_path: String,
    pub self_path: String,
}

impl Cred {
    pub fn parse(origin: &str, payload: &Value) -> Result<Self> {
        let user_id = payload["user_id"]
            .as_i64()
            .or_else(|| payload["user_id"].as_str().and_then(|s| s.parse().ok()))
            .context("站点凭据缺少用户 id")?;
        let token = payload["token"]
            .as_str()
            .filter(|t| !t.is_empty())
            .map(str::to_string);
        let cookie = payload["cookie"]
            .as_str()
            .filter(|c| !c.is_empty())
            .map(str::to_string);
        if token.is_none() && cookie.is_none() {
            anyhow::bail!("站点凭据缺少访问令牌或会话");
        }
        Ok(Self {
            origin: origin.to_string(),
            token,
            cookie,
            user_id,
            identity: payload["identity"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(64)
                .collect(),
            done_field: path_or(payload, "done_field", DEFAULT_DONE),
            receipt_field: path_or(payload, "receipt_field", DEFAULT_RECEIPT),
            checkin_path: path_or(payload, "checkin_path", DEFAULT_CHECKIN_PATH),
            status_path: if payload.get("status_path").is_some() {
                path_or(payload, "status_path", DEFAULT_CHECKIN_PATH)
            } else {
                path_or(payload, "checkin_path", DEFAULT_CHECKIN_PATH)
            },
            self_path: path_or(payload, "self_path", DEFAULT_SELF_PATH),
        })
    }

    /// 账本里用的账号键：有标识用标识，没有就用用户 id，保证稳定。
    pub fn account(&self) -> String {
        if self.identity.is_empty() {
            self.user_id.to_string()
        } else {
            self.identity.clone()
        }
    }

    fn headers(&self) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(ACCEPT, HeaderValue::from_static("application/json"));
        if let Some(token) = &self.token
            && let Ok(v) = HeaderValue::from_str(&format!("Bearer {token}"))
        {
            h.insert(AUTHORIZATION, v);
        }
        if let Some(cookie) = &self.cookie
            && let Ok(v) = HeaderValue::from_str(cookie)
        {
            h.insert(COOKIE, v);
        }
        if let Ok(v) = HeaderValue::from_str(&self.user_id.to_string()) {
            h.insert(USER_HEADER.clone(), v);
        }
        h
    }
}

fn path_or(payload: &Value, key: &str, default: &'static str) -> String {
    payload[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(120).collect())
        .unwrap_or_else(|| default.to_string())
}

fn dig<'a>(v: &'a Value, path: &str) -> &'a Value {
    let mut cur = v;
    for part in path.split('.') {
        cur = &cur[part];
    }
    cur
}

fn site_of(origin: &str) -> String {
    url::Url::parse(origin)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| origin.chars().take(60).collect())
}

/// 拼接口地址，并且必须落在站点自己的 origin 内。
///
/// `checkin_path` / `self_path` 来自凭据 payload（自定义站点会覆盖默认值），云端
/// 直接信任 payload —— 所以必须自己守。否则一份被改过的 payload 就能让这个租户的
/// 授权（Bearer + Cookie）被发到任意域名。三处请求都走这里。
fn endpoint(base: &url::Url, path: &str) -> Result<url::Url, &'static str> {
    match base.join(path) {
        Ok(u) if u.origin() == base.origin() => Ok(u),
        _ => Err("签到接口地址不合法"),
    }
}

fn today_state(body: &Value, field: &str) -> Option<bool> {
    if body["success"] != true || body["data"].get("enabled").is_some_and(|v| v != true) {
        return None;
    }
    dig(&body["data"], field).as_bool()
}

fn is_unauthenticated(body: &Value) -> bool {
    let msg = body["message"].as_str().unwrap_or_default();
    msg.contains("未登录") || msg.contains("access token") || msg.contains("无权")
}

fn retry_after_secs(res: &reqwest::Response) -> i64 {
    let secs = res
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(300);
    secs.clamp(60, 3 * 3600)
}

/// 读状态：`Some(true)` 今天已签，`Some(false)` 还没签，`None` 查不到（站点不支持或返回异常）。
async fn read_status(
    client: &reqwest::Client,
    base: &url::Url,
    cred: &Cred,
) -> Result<Option<bool>, AuthOrTransient> {
    let url = match endpoint(base, &cred.status_path) {
        Ok(u) => u,
        Err(msg) => return Err(AuthOrTransient::Transient(msg.into())),
    };
    let res = client
        .get(url)
        .headers(cred.headers())
        .send()
        .await
        .map_err(|_| AuthOrTransient::Transient("状态查询没有回应".into()))?;
    match res.status() {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            return Err(AuthOrTransient::Auth("站点登录已失效".into()));
        }
        StatusCode::TOO_MANY_REQUESTS => {
            return Err(AuthOrTransient::RateLimited(retry_after_secs(&res)));
        }
        s if s != StatusCode::OK => {
            return Err(AuthOrTransient::Transient(format!("状态查询返回 {s}")));
        }
        _ => {}
    }
    let body: Value = res.json().await.unwrap_or(Value::Null);
    if body["success"] == Value::Bool(false) {
        if is_unauthenticated(&body) {
            return Err(AuthOrTransient::Auth("站点登录已失效".into()));
        }
        return Ok(None);
    }
    Ok(today_state(&body, &cred.done_field))
}

enum AuthOrTransient {
    RateLimited(i64),
    Auth(String),
    Transient(String),
}

enum Submitted {
    Done(String),
    RateLimited(i64),
    Auth(String),
    Rejected(String),
    /// 请求发出后没有拿到可信回执：可能已提交，也可能没有
    Unknown,
}

async fn submit(client: &reqwest::Client, base: &url::Url, cred: &Cred) -> Submitted {
    let Ok(url) = endpoint(base, &cred.checkin_path) else {
        return Submitted::Rejected("签到接口地址不合法".into());
    };
    let res = client.post(url).headers(cred.headers()).send().await;
    let res = match res {
        Ok(r) => r,
        // 连接失败也可能是请求已送达但回执丢了，一律按结果不明处理
        Err(_) => return Submitted::Unknown,
    };
    let status = res.status();
    if status == StatusCode::TOO_MANY_REQUESTS {
        return Submitted::RateLimited(retry_after_secs(&res));
    }
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return Submitted::Auth("站点登录已失效".into());
    }
    if status.is_server_error() {
        return Submitted::Unknown;
    }
    if !status.is_success() {
        return Submitted::Rejected(format!("站点返回 {status}"));
    }
    let body: Value = res.json().await.unwrap_or(Value::Null);
    if body["success"] == Value::Bool(true) {
        let award = dig(&body["data"], &cred.receipt_field);
        let detail = match award.as_i64() {
            Some(n) => format!("签到成功，获得 {n}"),
            None => "签到成功".to_string(),
        };
        return Submitted::Done(detail);
    }
    if body["success"] != false {
        return Submitted::Unknown;
    }
    let msg = body["message"]
        .as_str()
        .unwrap_or("站点没有说明原因")
        .to_string();
    if msg.contains("已签到") || msg.contains("已经签到") || msg.to_lowercase().contains("already")
    {
        return Submitted::Done("今天已经签过".into());
    }
    Submitted::Rejected(msg.chars().take(120).collect())
}

/// 余额：尽力而为，读不到不影响签到结论。
async fn read_balance(client: &reqwest::Client, base: &url::Url, cred: &Cred) -> Option<Value> {
    if cred.self_path.is_empty() {
        return None;
    }
    let url = endpoint(base, &cred.self_path).ok()?;
    let res = client.get(url).headers(cred.headers()).send().await.ok()?;
    let body: Value = res.json().await.ok()?;
    let quota = body["data"]["quota"].as_i64()?;
    let per_unit = body["data"]["quota_per_unit"].as_i64().unwrap_or(500_000);
    Some(json!({ "quota": quota, "per_unit": per_unit }))
}

/// 执行一次签到。调用方已经算好业务日，并保证同一任务同一业务日只有一个作业。
pub async fn checkin(
    pool: &SqlitePool,
    allow_private: bool,
    tenant: TenantId,
    cred: &Cred,
    business_day: &str,
) -> Result<Verdict> {
    let (client, base) = http::client_for(&cred.origin, allow_private).await?;
    let key = ClaimKey {
        site: &site_of(&cred.origin),
        account: &cred.account(),
        item: "checkin",
        day: business_day,
    };

    match ledger::begin(pool, tenant, &key).await? {
        Slot::Done => {
            return Ok(Verdict::Already {
                detail: "今天已经签过".into(),
            });
        }
        Slot::InFlight => {
            return Ok(Verdict::Retry {
                after: 60,
                detail: "上一笔签到还在处理中".into(),
            });
        }
        Slot::Uncertain => return recheck(pool, tenant, &key, &client, &base, cred).await,
        Slot::Fresh => {}
    }

    match read_status(&client, &base, cred).await {
        Ok(Some(true)) => {
            ledger::settle(pool, tenant, &key).await?;
            return Ok(Verdict::Already {
                detail: "今天已经签过".into(),
            });
        }
        Ok(Some(false)) => {}
        Ok(None) => {
            ledger::abort(pool, tenant, &key).await?;
            return Ok(Verdict::Failed {
                detail: "无法确认今日状态或活动未开放，未提交".into(),
            });
        }
        Err(AuthOrTransient::RateLimited(after)) => {
            ledger::abort(pool, tenant, &key).await?;
            return Ok(Verdict::Retry {
                after,
                detail: "状态查询限流，未提交".into(),
            });
        }
        Err(AuthOrTransient::Auth(msg)) => {
            ledger::abort(pool, tenant, &key).await?;
            return Ok(Verdict::NeedsAuth { detail: msg });
        }
        Err(AuthOrTransient::Transient(msg)) => {
            ledger::abort(pool, tenant, &key).await?;
            return Ok(Verdict::Retry {
                after: 120,
                detail: msg,
            });
        }
    }

    match submit(&client, &base, cred).await {
        Submitted::Done(detail) => {
            // 上游返回成功后可能仍在处理，确认到账前只允许只读复核。
            if !matches!(read_status(&client, &base, cred).await, Ok(Some(true))) {
                ledger::mark_uncertain(pool, tenant, &key).await?;
                return Ok(Verdict::Uncertain {
                    detail: "收到签到回执，今日状态仍未确认，请到站点核对".into(),
                });
            }
            ledger::settle(pool, tenant, &key).await?;
            let balance = read_balance(&client, &base, cred).await;
            Ok(Verdict::Done { detail, balance })
        }
        Submitted::RateLimited(after) => {
            ledger::abort(pool, tenant, &key).await?;
            Ok(Verdict::Retry {
                after,
                detail: "站点限流，稍后再试".into(),
            })
        }
        Submitted::Auth(msg) => {
            ledger::abort(pool, tenant, &key).await?;
            Ok(Verdict::NeedsAuth { detail: msg })
        }
        Submitted::Rejected(msg) => {
            ledger::abort(pool, tenant, &key).await?;
            Ok(Verdict::Failed { detail: msg })
        }
        Submitted::Unknown => {
            // 提交后没有回执：只回查，绝不重发
            ledger::mark_uncertain(pool, tenant, &key).await?;
            recheck(pool, tenant, &key, &client, &base, cred).await
        }
    }
}

async fn recheck(
    pool: &SqlitePool,
    tenant: TenantId,
    key: &ClaimKey<'_>,
    client: &reqwest::Client,
    base: &url::Url,
    cred: &Cred,
) -> Result<Verdict> {
    match read_status(client, base, cred).await {
        Ok(Some(true)) => {
            ledger::settle(pool, tenant, key).await?;
            Ok(Verdict::Already {
                detail: "回查确认今天已签到".into(),
            })
        }
        Ok(Some(false)) => Ok(Verdict::Uncertain {
            detail: "回查暂未显示今天已签到，已停止提交，请手动核实".into(),
        }),
        Ok(None) => Ok(Verdict::Uncertain {
            detail: "提交后无法确认状态，请手动核实".into(),
        }),
        Err(AuthOrTransient::RateLimited(_)) => Ok(Verdict::Uncertain {
            detail: "回查限流，已停止提交，请手动核实".into(),
        }),
        Err(AuthOrTransient::Auth(msg)) => Ok(Verdict::NeedsAuth { detail: msg }),
        Err(AuthOrTransient::Transient(msg)) => Ok(Verdict::Uncertain {
            detail: format!("回查失败：{msg}；为避免重复提交已停止，请稍后手动核实"),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cred_parses_defaults_and_overrides() {
        let c = Cred::parse(
            "https://x.example",
            &json!({"token": "abc", "user_id": 7, "identity": "alice"}),
        )
        .unwrap();
        assert_eq!(c.user_id, 7);
        assert_eq!(c.done_field, DEFAULT_DONE);
        assert_eq!(c.account(), "alice");

        let c = Cred::parse(
            "https://x.example",
            &json!({"cookie": "s=1", "user_id": "9", "done_field": "checked_in"}),
        )
        .unwrap();
        assert_eq!(c.user_id, 9);
        assert_eq!(c.account(), "9");
        assert_eq!(c.done_field, "checked_in");
        assert!(c.token.is_none());
    }

    #[test]
    fn user_id_is_mandatory() {
        assert!(Cred::parse("https://x.example", &json!({"token": "abc"})).is_err());
        assert!(Cred::parse("https://x.example", &json!({"user_id": 1})).is_err());
    }

    #[test]
    fn endpoints_must_stay_on_the_site_origin() {
        let base = url::Url::parse("https://api.example.com").unwrap();
        assert!(endpoint(&base, "/api/user/checkin").is_ok());
        assert!(endpoint(&base, "/../api/user/checkin").is_ok());
        for off_site in [
            "https://evil.example/x",
            "//evil.example/x",
            "javascript:alert(1)",
        ] {
            assert!(
                endpoint(&base, off_site).is_err(),
                "{off_site} 不该被当成站内接口"
            );
        }
    }
}
