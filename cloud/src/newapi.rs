//! New API 站点签到：纯 HTTP，不开浏览器。
//!
//! 分三层：`waf` 只算挑战，`outbound` 管一次往返与 cookie，这里只做 New API 的协议
//! 编排 —— 先查状态，已签就跳过；提交拿回执；提交后结果不明只回查、不重发。
//!
//! 字段路径可以由凭据覆盖（自定义站点），默认是 New API 的形状。

use anyhow::{Context, Result};
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};
use sqlx::SqlitePool;

use crate::executor::Verdict;
use crate::http;
use crate::ledger::{self, ClaimKey, Slot};
use crate::models::TenantId;
use crate::outbound::{self, PageKind, Probe, Reply};
use crate::readings::{Balance, BalanceReading, Reward};
use crate::waf::CookieJar;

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

    /// 鉴权头。**不含 `Cookie`** —— 会话与 WAF 挑战解出的 cookie 由 [`Probe`] 统一
    /// 拼进去，否则挑战后的新 cookie 会漏在请求外面。
    fn auth_headers(&self) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(ACCEPT, HeaderValue::from_static("application/json"));
        if let Some(token) = &self.token
            && let Ok(v) = HeaderValue::from_str(&format!("Bearer {token}"))
        {
            h.insert(AUTHORIZATION, v);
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

/// 「站点没让请求进业务」的统一说法：明确告诉用户这次**没有提交**，以及该怎么办。
fn page_reason(kind: PageKind) -> String {
    match kind {
        PageKind::Waf => "云端出口被站点 WAF 拦下，签到没有提交；请稍后重试或改用本机执行".into(),
        PageKind::Manual => "站点要求人机验证，云端无法完成；请改用本机执行".into(),
        PageKind::Plain => "站点返回的是网页而不是接口数据，可能要求登录或被防护拦截".into(),
    }
}

/// 读状态：`Some(true)` 今天已签，`Some(false)` 还没签，`None` 查不到（站点不支持或返回异常）。
async fn read_status(
    probe: &mut Probe<'_>,
    base: &url::Url,
    cred: &Cred,
) -> Result<Option<bool>, AuthOrTransient> {
    let url = outbound::site_url(base, &cred.status_path)
        .map_err(|msg| AuthOrTransient::Transient(msg.into()))?;
    match probe.get(url, Some(&cred.auth_headers())).await {
        Reply::Json(body) => {
            if body["success"] == Value::Bool(false) {
                if is_unauthenticated(&body) {
                    return Err(AuthOrTransient::Auth("站点登录已失效".into()));
                }
                return Ok(None);
            }
            Ok(today_state(&body, &cred.done_field))
        }
        Reply::RateLimited(after) => Err(AuthOrTransient::RateLimited(after)),
        Reply::Auth(msg) => Err(AuthOrTransient::Auth(msg)),
        Reply::Page(kind) => Err(AuthOrTransient::Blocked(page_reason(kind))),
        Reply::Transport(msg) => Err(AuthOrTransient::Transient(msg)),
        Reply::Other(status) => Err(AuthOrTransient::Transient(format!("状态查询返回 {status}"))),
    }
}

enum AuthOrTransient {
    RateLimited(i64),
    Auth(String),
    Transient(String),
    /// 请求被挡在业务之外，或站点要求人工介入。重试不会变好，也不该记成「结果不明」。
    Blocked(String),
}

enum Submitted {
    Done(Option<Reward>),
    Already,
    RateLimited(i64),
    Auth(String),
    Rejected(String),
    /// 被防护挡下 / 要人机验证：确定没有进入业务，可以安全收账
    Blocked(String),
    /// 请求发出后没有拿到可信回执：可能已提交，也可能没有
    Unknown,
}

async fn submit(probe: &mut Probe<'_>, base: &url::Url, cred: &Cred) -> Submitted {
    let Ok(url) = outbound::site_url(base, &cred.checkin_path) else {
        return Submitted::Rejected("签到接口地址不合法".into());
    };
    let body = match probe.post(url, Some(&cred.auth_headers())).await {
        Reply::Json(body) => body,
        Reply::RateLimited(after) => return Submitted::RateLimited(after),
        Reply::Auth(msg) => return Submitted::Auth(msg),
        // 5xx 与网络故障：请求可能已经落到业务层，一律按结果不明处理
        Reply::Transport(_) => return Submitted::Unknown,
        // 挑战页 / 验证页：被挡在业务之前，确定没有提交
        Reply::Page(kind) => return Submitted::Blocked(page_reason(kind)),
        Reply::Other(status) => return Submitted::Rejected(format!("站点返回 {status}")),
    };
    if body["success"] == Value::Bool(true) {
        return Submitted::Done(Reward::newapi(&body["data"], &cred.receipt_field));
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
        return Submitted::Already;
    }
    Submitted::Rejected(msg.chars().take(120).collect())
}

/// 余额：尽力而为，读不到不影响签到结论。
async fn read_balance(probe: &mut Probe<'_>, base: &url::Url, cred: &Cred) -> Option<Balance> {
    if cred.self_path.is_empty() {
        return None;
    }
    let url = outbound::site_url(base, &cred.self_path).ok()?;
    let Reply::Json(body) = probe.get(url, Some(&cred.auth_headers())).await else {
        return None;
    };
    if body["success"] != true {
        return None;
    }
    let data = &body["data"];
    if data.get("id").is_some() && data["id"].as_i64() != Some(cred.user_id) {
        return None;
    }
    Some(Balance {
        quota: data["quota"].as_u64()?,
        per_unit: data["quota_per_unit"].as_u64().unwrap_or(0),
    })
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
    let mut probe = Probe::new(&client, CookieJar::from_header(cred.cookie.as_deref()));

    // 预检不占账本名额：先问清站点有没有开签到、要不要人机验证。
    // 拿不到（老版本站点没有 /api/status）就照常往下走，不阻塞。
    if let Some(site) = outbound::probe_site(&mut probe, &base).await {
        if site.turnstile_check == Some(true) {
            return Ok(Verdict::Failed {
                detail: "站点签到要求人机验证，云端无法完成；请改用本机执行".into(),
            });
        }
        if site.checkin_enabled == Some(false) {
            return Ok(Verdict::Failed {
                detail: "站点没有开启签到活动".into(),
            });
        }
    }

    let key = ClaimKey {
        site: &site_of(&cred.origin),
        account: &cred.account(),
        item: "checkin",
        day: business_day,
    };

    match ledger::begin(pool, tenant, &key).await? {
        Slot::Done => {
            return Ok(Verdict::Already {
                balance: None,
                detail: "今天已经签过".into(),
            });
        }
        Slot::InFlight => {
            return Ok(Verdict::Retry {
                after: 60,
                detail: "上一笔签到还在处理中".into(),
            });
        }
        Slot::Uncertain => return recheck(pool, tenant, &key, &mut probe, &base, cred).await,
        Slot::Fresh => {}
    }

    match read_status(&mut probe, &base, cred).await {
        Ok(Some(true)) => {
            ledger::settle(pool, tenant, &key).await?;
            let mut reading = BalanceReading::default();
            reading.record_before(read_balance(&mut probe, &base, cred).await);
            return Ok(Verdict::Already {
                balance: Some(json!({"balance":reading})),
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
        Err(AuthOrTransient::Blocked(msg)) => {
            ledger::abort(pool, tenant, &key).await?;
            return Ok(Verdict::Failed { detail: msg });
        }
        Err(AuthOrTransient::Transient(msg)) => {
            ledger::abort(pool, tenant, &key).await?;
            return Ok(Verdict::Retry {
                after: 120,
                detail: msg,
            });
        }
    }

    let mut reading = BalanceReading::default();
    reading.record_before(read_balance(&mut probe, &base, cred).await);
    match submit(&mut probe, &base, cred).await {
        reply @ (Submitted::Done(_) | Submitted::Already) => {
            // 上游返回成功后可能仍在处理，确认到账前只允许只读复核。
            if !matches!(read_status(&mut probe, &base, cred).await, Ok(Some(true))) {
                ledger::mark_uncertain(pool, tenant, &key).await?;
                return Ok(Verdict::Uncertain {
                    detail: "收到签到回执，今日状态仍未确认，请到站点核对".into(),
                });
            }
            ledger::settle(pool, tenant, &key).await?;
            reading.record_after(read_balance(&mut probe, &base, cred).await);
            let Submitted::Done(reward) = reply else {
                return Ok(Verdict::Already {
                    detail: "今天已经签过".into(),
                    balance: Some(json!({"balance":reading})),
                });
            };
            let detail = "签到成功".into();
            reading.reward = reward;
            Ok(Verdict::Done {
                detail,
                balance: Some(json!({"balance":reading})),
            })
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
        Submitted::Blocked(msg) => {
            // 没进业务，账本可以干净收回，下次还能正常跑
            ledger::abort(pool, tenant, &key).await?;
            Ok(Verdict::Failed { detail: msg })
        }
        Submitted::Unknown => {
            // 提交后没有回执：只回查，绝不重发
            ledger::mark_uncertain(pool, tenant, &key).await?;
            recheck(pool, tenant, &key, &mut probe, &base, cred).await
        }
    }
}

async fn recheck(
    pool: &SqlitePool,
    tenant: TenantId,
    key: &ClaimKey<'_>,
    probe: &mut Probe<'_>,
    base: &url::Url,
    cred: &Cred,
) -> Result<Verdict> {
    match read_status(probe, base, cred).await {
        Ok(Some(true)) => {
            ledger::settle(pool, tenant, key).await?;
            Ok(Verdict::Already {
                balance: None,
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
        // 已经提交过，回查被挡不能当成「没签」——保守报待核实
        Err(AuthOrTransient::Blocked(msg)) => Ok(Verdict::Uncertain {
            detail: format!("{msg}；无法确认是否已签到，请手动核实"),
        }),
        Err(AuthOrTransient::Transient(msg)) => Ok(Verdict::Uncertain {
            detail: format!("回查失败：{msg}；为避免重复提交已停止，请稍后手动核实"),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// 会话 cookie 必须留给通道层拼，鉴权头里带一份就会盖掉挑战后的新 cookie。
    #[test]
    fn auth_headers_never_carry_cookies() {
        let c = Cred::parse(
            "https://x.example",
            &json!({"token": "abc", "cookie": "session=1", "user_id": 7}),
        )
        .unwrap();
        let h = c.auth_headers();
        assert!(h.get(reqwest::header::COOKIE).is_none());
        assert_eq!(h.get(USER_HEADER).unwrap(), "7");
        assert!(
            h.get(AUTHORIZATION)
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("Bearer ")
        );
    }

    #[test]
    fn status_path_falls_back_to_checkin_path() {
        let c = Cred::parse(
            "https://x.example",
            &json!({"token": "t", "user_id": 1, "checkin_path": "/api/user/checkin"}),
        )
        .unwrap();
        assert_eq!(c.status_path, "/api/user/checkin");
        let c = Cred::parse(
            "https://x.example",
            &json!({"token": "t", "user_id": 1, "status_path": "/api/user/checkin/status"}),
        )
        .unwrap();
        assert_eq!(c.status_path, "/api/user/checkin/status");
    }
}
