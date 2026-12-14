//! 两端共用同一个协议。只接受用户主动授权的访问令牌，不接触客户端文件。
use reqwest::Client;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Site {
    Workbuddy,
    Xingchi,
}
impl Site {
    pub fn id(self) -> &'static str {
        match self {
            Self::Workbuddy => "workbuddy",
            Self::Xingchi => "xingchi",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Workbuddy => "WorkBuddy",
            Self::Xingchi => "星驰 API",
        }
    }
    pub fn kind(self) -> &'static str {
        match self {
            Self::Workbuddy => "workbuddy-checkin",
            Self::Xingchi => "xingchi-checkin",
        }
    }
    pub fn credential(self) -> &'static str {
        match self {
            Self::Workbuddy => "workbuddy-access",
            Self::Xingchi => "xingchi-access",
        }
    }
    pub fn origin(self) -> &'static str {
        match self {
            Self::Workbuddy => "https://copilot.tencent.com",
            Self::Xingchi => "https://api.xingchiapi.com",
        }
    }
}
const XINGCHI: &str = "/api/v1/user/checkin";
const STATUS: &str = "/v2/billing/meter/checkin-activity-status";
const CLAIM: &str = "/v2/billing/meter/daily-checkin";

pub fn today() -> String {
    (chrono::Utc::now() + chrono::Duration::hours(8))
        .date_naive()
        .to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Ready,
    Signed,
    Inactive,
    Auth,
    Retry,
    Unknown,
}
impl State {
    pub fn detail(self) -> &'static str {
        match self {
            Self::Ready => "今日可签到",
            Self::Signed => "已确认今日签到",
            Self::Inactive => "签到活动未开放",
            Self::Auth => "授权不可用，请更新访问令牌",
            Self::Retry => "暂时不可用或限流，稍后重试",
            Self::Unknown => "无法确认今日状态，未提交",
        }
    }
}

fn flag(v: &Value) -> Option<bool> {
    v.as_bool().or_else(|| match v.as_u64() {
        Some(1) => Some(true),
        Some(0) => Some(false),
        _ => None,
    })
}
fn parse(site: Site, v: &Value) -> State {
    if v["code"].as_i64() != Some(0) {
        return State::Unknown;
    }
    let data = &v["data"];
    let (active, signed) = match site {
        Site::Workbuddy => ("active", "today_checked_in"),
        Site::Xingchi => {
            if data
                .get("today")
                .is_some_and(|v| v.as_str() != Some(today().as_str()))
            {
                return State::Unknown;
            }
            ("enabled", "claimed_today")
        }
    };
    match (flag(&data[active]), flag(&data[signed])) {
        (Some(false), _) => State::Inactive,
        (Some(true), Some(true)) => State::Signed,
        (Some(true), Some(false)) => State::Ready,
        _ => State::Unknown,
    }
}

pub fn valid(token: &str) -> bool {
    !token.is_empty() && token.len() <= 4096 && token.bytes().all(|b| b.is_ascii_graphic())
}

pub struct Api<'a> {
    pub site: Site,
    client: Client,
    /// 直连（或环境变量代理）连接失败时重建请求用的客户端。
    /// 桌面端注入系统代理客户端；云端执行器不设（服务器只认环境变量/直连）。
    fallback: Option<Client>,
    token: &'a str,
    origin: &'a str,
}
impl<'a> Api<'a> {
    pub fn new(site: Site, client: Client, token: &'a str) -> Self {
        Self {
            site,
            client,
            fallback: None,
            token,
            origin: site.origin(),
        }
    }
    /// 连接都没建立起来时改走这份客户端再试一次（与 `crate::net` 的兜底策略一致）。
    /// 只在 `is_connect` 时重试：请求尚未发到应用层，不会造成重复提交。
    pub fn with_fallback(mut self, client: Client) -> Self {
        self.fallback = Some(client);
        self
    }
    #[cfg(test)]
    pub fn mock(site: Site, token: &'a str, origin: &'a str) -> Self {
        assert!(origin.starts_with("http://127.0.0.1:"));
        Self {
            site,
            token,
            origin,
            fallback: None,
            client: Client::builder()
                .no_proxy()
                .timeout(std::time::Duration::from_secs(3))
                .build()
                .unwrap(),
        }
    }
    fn request_to(&self, client: &Client, claim: bool) -> reqwest::RequestBuilder {
        use reqwest::Method;
        let (method, path) = match (self.site, claim) {
            (Site::Workbuddy, false) => (Method::POST, STATUS),
            (Site::Workbuddy, true) => (Method::POST, CLAIM),
            (Site::Xingchi, false) => (Method::GET, XINGCHI),
            (Site::Xingchi, true) => (Method::POST, XINGCHI),
        };
        client
            .request(method, format!("{}{path}", self.origin))
            .bearer_auth(self.token)
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
    }
    async fn send(&self, claim: bool) -> Result<reqwest::Response, reqwest::Error> {
        match self.request_to(&self.client, claim).send().await {
            Err(e) if e.is_connect() => match &self.fallback {
                Some(client) => self.request_to(client, claim).send().await,
                None => Err(e),
            },
            other => other,
        }
    }
    pub async fn status(&self) -> State {
        if !valid(self.token) {
            return State::Auth;
        }
        let Ok(response) = self.send(false).await else {
            return State::Retry;
        };
        match response.status().as_u16() {
            401 | 403 => State::Auth,
            429 | 500..=599 => State::Retry,
            200 => response
                .json::<Value>()
                .await
                .map(|v| parse(self.site, &v))
                .unwrap_or(State::Unknown),
            _ => State::Unknown,
        }
    }
    // 调用方必须先持久登记。即使写请求断线，也只回查，不重新发一次。
    pub async fn submit_once(&self, day: &str) -> bool {
        if today() != day {
            return false;
        }
        let _ = self.send(true).await;
        self.status().await == State::Signed && today() == day
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn requires_explicit_status() {
        for value in [
            json!({}),
            json!({"code":1,"data":{"active":true,"today_checked_in":false}}),
            json!({"code":0,"data":{"active":true}}),
            json!({"code":0,"data":{"active":true,"today_checked_in":"false"}}),
        ] {
            assert_eq!(parse(Site::Workbuddy, &value), State::Unknown);
        }
        assert_eq!(
            parse(Site::Workbuddy, &json!({"code":0,"data":{"active":false}})),
            State::Inactive
        );
        assert_eq!(
            parse(
                Site::Workbuddy,
                &json!({"code":0,"data":{"active":1,"today_checked_in":0}})
            ),
            State::Ready
        );
        assert_eq!(
            parse(
                Site::Workbuddy,
                &json!({"code":0,"data":{"active":true,"today_checked_in":true}})
            ),
            State::Signed
        );
        assert!(!valid("a b"));
    }
}
