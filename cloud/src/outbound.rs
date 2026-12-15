//! 带防护处理的出站请求：一次往返，必要时解一次 WAF 挑战。
//!
//! New API 站点前面可能挂着阿里云盾。没带 `acw_sc__v2` 时它回 **200 + HTML**
//! 而不是 4xx —— 直接 `res.json()` 会得到 `Null`，上层只能报「结果不明」，
//! 用户根本看不出是被拦了。所以这里把「发了什么、回来的是什么」先分清楚：
//!
//! - 业务 JSON → [`Reply::Json`]
//! - 挑战页 / 人机验证页 / 普通网页 → [`Reply::Page`]，三者分开
//! - 限流、鉴权失败、5xx、网络故障各自独立
//!
//! cookie 归 [`Probe`] 管：凭据里的会话打底，响应下发的 `Set-Cookie` 逐个吸收，
//! WAF 解出来的 `acw_sc__v2` 也写回同一个 jar，后续请求自然带上去。

use reqwest::StatusCode;
use reqwest::header::{ACCEPT, CONTENT_TYPE, COOKIE, HeaderMap, HeaderValue, RETRY_AFTER};
use serde_json::Value;
use url::Url;

use crate::waf::{self, CookieJar};

/// 单次响应体上限。正常接口几 KB，网页挑战页几十 KB，超过这个数说明不对劲。
const MAX_BODY: usize = 1024 * 1024;

/// 站点真实返回了什么。只描述事实，怎么定性由调用方决定。
#[derive(Debug)]
pub enum Reply {
    Json(Value),
    /// 200 但不是 JSON
    Page(PageKind),
    RateLimited(i64),
    /// 凭据不被接受，带一句可以直接给用户看的原因
    Auth(String),
    /// 5xx 或网络故障：请求可能已到达业务层，结果不可知
    Transport(String),
    Other(StatusCode),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageKind {
    /// 阿里云盾挑战（解过一次仍被挡）
    Waf,
    /// 要求人机验证，云端做不了
    Manual,
    /// 其它网页：登录页、维护页等
    Plain,
}

/// 一次签到过程共享的请求上下文。
pub struct Probe<'a> {
    client: &'a reqwest::Client,
    jar: CookieJar,
}

impl<'a> Probe<'a> {
    pub fn new(client: &'a reqwest::Client, jar: CookieJar) -> Self {
        Self { client, jar }
    }

    pub fn jar(&self) -> &CookieJar {
        &self.jar
    }

    /// 带鉴权头 GET。`auth` 里不要放 `Cookie` —— cookie 由这里统一拼。
    pub async fn get(&mut self, url: Url, auth: Option<&HeaderMap>) -> Reply {
        self.exec(reqwest::Method::GET, url, auth).await
    }

    /// 带鉴权头 POST（空 body，New API 的签到不接受参数）。
    pub async fn post(&mut self, url: Url, auth: Option<&HeaderMap>) -> Reply {
        self.exec(reqwest::Method::POST, url, auth).await
    }

    async fn exec(&mut self, method: reqwest::Method, url: Url, auth: Option<&HeaderMap>) -> Reply {
        // 最多两趟：第一趟拿到 arg1 就解算并重发，第二趟还被挡就是真被挡。
        //
        // POST 也允许这一次重发：acw 挑战在请求进入业务之前拦截，被挡下意味着
        // 站点没收到这笔签到，重发不会造成重复提交。第二趟失败按未提交处理。
        for attempt in 0..2 {
            let mut req = self.client.request(method.clone(), url.clone());
            if let Some(headers) = auth {
                req = req.headers(headers.clone());
            }
            if let Some(cookie) = self.jar.header_value() {
                req = req.header(COOKIE, cookie);
            }
            let res = match req.send().await {
                Ok(r) => r,
                Err(e) => {
                    tracing::debug!(error = %e, "出站请求失败");
                    return Reply::Transport(describe(&e));
                }
            };
            self.jar.absorb(res.headers());

            let status = res.status();
            if status == StatusCode::TOO_MANY_REQUESTS {
                return Reply::RateLimited(retry_after_secs(res.headers()));
            }
            if status == StatusCode::UNAUTHORIZED {
                return Reply::Auth("站点登录已失效，请重新授权".into());
            }
            if status == StatusCode::FORBIDDEN {
                return Reply::Auth("站点拒绝了这次请求：访问令牌可能没有签到接口的权限".into());
            }
            if status.is_server_error() {
                return Reply::Transport(format!("站点返回 {status}"));
            }
            if !status.is_success() {
                return Reply::Other(status);
            }

            let content_type = res
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or_default()
                .to_string();
            if res.content_length().is_some_and(|n| n > MAX_BODY as u64) {
                return Reply::Page(PageKind::Plain);
            }
            let bytes = match res.bytes().await {
                Ok(b) => b,
                Err(e) => {
                    tracing::debug!(error = %e, "读取响应体失败");
                    return Reply::Transport(describe(&e));
                }
            };
            if bytes.len() > MAX_BODY {
                return Reply::Page(PageKind::Plain);
            }
            let body = String::from_utf8_lossy(&bytes);

            if let Some(arg1) = waf::challenge_of(Some(&content_type), &body) {
                if attempt == 0
                    && let Some(cookie) = waf::solve(arg1)
                {
                    self.jar.set("acw_sc__v2", &cookie);
                    continue;
                }
                return Reply::Page(PageKind::Waf);
            }
            if let Ok(value) = serde_json::from_str(&body) {
                return Reply::Json(value);
            }
            if waf::needs_manual_verification(&body) {
                return Reply::Page(PageKind::Manual);
            }
            return Reply::Page(PageKind::Plain);
        }
        Reply::Page(PageKind::Waf)
    }
}

/// 给探测请求用的浏览器式 `Accept`：让 WAF 把挑战页发出来，而不是直接拒。
pub fn browser_accept() -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert(
        ACCEPT,
        HeaderValue::from_static(
            "text/html,application/xhtml+xml,application/json;q=0.9,*/*;q=0.8",
        ),
    );
    h
}

/// 拼接口地址，并且必须落在站点自己的 origin 内。
///
/// 路径来自凭据 payload（自定义站点会覆盖默认值），云端直接信任 payload ——
/// 所以必须自己守。否则一份被改过的 payload 就能让这个租户的授权（Bearer + Cookie）
/// 被发到任意域名。
pub fn site_url(base: &Url, path: &str) -> Result<Url, &'static str> {
    match base.join(path) {
        Ok(u) if u.origin() == base.origin() => Ok(u),
        _ => Err("签到接口地址不合法"),
    }
}

/// New API 的公开状态接口：不用登录就能问「有没有开签到、要不要人机验证」。
pub const SITE_STATUS_PATH: &str = "/api/status";

#[derive(Debug, Default)]
pub struct SiteStatus {
    pub checkin_enabled: Option<bool>,
    pub turnstile_check: Option<bool>,
    pub quota_per_unit: Option<i64>,
    pub version: Option<String>,
}

/// 绑定前 / 执行前的预检。拿不到就是 `None`（老版本站点没这个接口），不阻塞签到。
///
/// 顺带把 WAF cookie 装进 jar —— 这一趟本来就该像浏览器一样先被挑战一次。
pub async fn probe_site(probe: &mut Probe<'_>, base: &Url) -> Option<SiteStatus> {
    let url = site_url(base, SITE_STATUS_PATH).ok()?;
    let headers = browser_accept();
    let Reply::Json(body) = probe.get(url, Some(&headers)).await else {
        return None;
    };
    if body["success"] != true {
        return None;
    }
    let data = &body["data"];
    Some(SiteStatus {
        checkin_enabled: data["checkin_enabled"].as_bool(),
        turnstile_check: data["turnstile_check"].as_bool(),
        quota_per_unit: data["quota_per_unit"].as_i64(),
        version: data["version"]
            .as_str()
            .map(|s| s.chars().take(32).collect()),
    })
}

fn retry_after_secs(headers: &HeaderMap) -> i64 {
    let secs = headers
        .get(RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(300);
    secs.clamp(60, 3 * 3600)
}

/// 只留一句人能看懂的描述：reqwest 的原始错误里带完整 URL，不该写进运行记录。
fn describe(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        return "站点响应超时".into();
    }
    // TLS 握手被拒时 reqwest 给的是 `kind: Request` + `Connect(..HandshakeFailure)`，
    // `is_connect()` 不一定为真。只看它会把「出口连不上这个站点」说成「请求没有完成」，
    // 运维拿着这句话根本没法排查。
    if looks_like_tls_failure(&cause_chain(e)) {
        return "和站点建立安全连接失败（TLS 握手被拒绝）；云端出口可能连不上这个站点".into();
    }
    if e.is_connect() {
        "连不上站点".into()
    } else if e.is_decode() {
        "站点响应无法解析".into()
    } else {
        "请求没有完成".into()
    }
}

/// 把整条错误链拼成小写文本，用来认 TLS / 证书一类失败。
fn cause_chain(e: &reqwest::Error) -> String {
    let mut text = String::new();
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(err) = cur {
        text.push_str(&err.to_string().to_ascii_lowercase());
        text.push(' ');
        cur = err.source();
    }
    text
}

fn looks_like_tls_failure(text: &str) -> bool {
    ["handshake", "certificate", "invalidcert", "tls alert"]
        .iter()
        .any(|k| text.contains(k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_must_stay_on_the_site_origin() {
        let base = Url::parse("https://api.example.com").unwrap();
        assert!(site_url(&base, "/api/user/checkin").is_ok());
        for off_site in [
            "https://evil.example/x",
            "//evil.example/x",
            "javascript:alert(1)",
        ] {
            assert!(
                site_url(&base, off_site).is_err(),
                "{off_site} 不该被当成站内接口"
            );
        }
    }

    /// 出口连不上站点时，运行记录里必须看得出是 TLS 层的问题，不能只剩「请求没有完成」。
    #[test]
    fn tls_handshake_failures_are_recognised() {
        assert!(looks_like_tls_failure(
            "error sending request hyper_util connect custom { error: alertreceived(handshakefailure) }"
        ));
        assert!(looks_like_tls_failure("invalid peer certificate: expired"));
        assert!(!looks_like_tls_failure("connection refused"));
        assert!(!looks_like_tls_failure(""));
    }

    #[test]
    fn retry_after_is_clamped() {
        let mut h = HeaderMap::new();
        h.insert(RETRY_AFTER, HeaderValue::from_static("5"));
        assert_eq!(retry_after_secs(&h), 60, "太短的下限拉到 60 秒");
        h.insert(RETRY_AFTER, HeaderValue::from_static("999999"));
        assert_eq!(retry_after_secs(&h), 3 * 3600, "太长的上限压到 3 小时");
        h.insert(RETRY_AFTER, HeaderValue::from_static("not-a-number"));
        assert_eq!(retry_after_secs(&h), 300);
        assert_eq!(retry_after_secs(&HeaderMap::new()), 300);
    }
}
