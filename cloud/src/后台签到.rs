//! 两端共用同一个协议。只接受用户主动授权的站点凭据，不接触客户端文件。
use crate::readings::{BalanceReading, Reward, Unit};
use reqwest::Client;
use serde_json::Value;
#[path = "签到流水.rs"]
pub mod agent;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Site {
    #[serde(rename = "workbuddy")]
    Workbuddy,
    /// 国际版。与国内版协议一致，但计费域名是 `www.workbuddy.ai`，
    /// 且平台标识是 `workbuddy-ai`——两者不能混用，所以分成两个站点。
    #[serde(rename = "workbuddy-ai")]
    WorkbuddyAi,
    Xingchi,
    /// MiniMax Code：官方 OAuth 设备授权 + 客户端签名签到接口（见 `minimax_login`）。
    /// 与星驰一样只认「短期 access + 滚动 refresh」，独立于 New API 一族。
    Minimax,
    /// 魔搭 ModelScope：静态 `ms-` 令牌 + Cookie 认证，签到由 login/info 幂等触发，
    /// 到账以魔粒账单为准（见 `modelscope`）。
    Modelscope,
    Agentrouter,
    #[serde(rename = "agentrouter-claim")]
    AgentrouterClaim,
}
impl Site {
    pub fn is_agent(self) -> bool {
        matches!(self, Self::Agentrouter | Self::AgentrouterClaim)
    }
    /// 账号密码直连（登录无 Turnstile）的站点。
    pub fn is_password(self) -> bool {
        self.is_agent()
    }
    /// WorkBuddy 两个版本共用一套计费接口形状。
    pub fn is_workbuddy(self) -> bool {
        matches!(self, Self::Workbuddy | Self::WorkbuddyAi)
    }
    pub fn id(self) -> &'static str {
        match self {
            Self::Workbuddy => "workbuddy",
            Self::WorkbuddyAi => "workbuddy-ai",
            Self::Xingchi => "xingchi",
            Self::Minimax => "minimax",
            Self::Modelscope => "modelscope",
            Self::Agentrouter => "agentrouter",
            Self::AgentrouterClaim => "agentrouter-claim",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Workbuddy => "WorkBuddy",
            Self::WorkbuddyAi => "WorkBuddy 国际版",
            Self::Xingchi => "星驰 API",
            Self::Minimax => "MiniMax Code",
            Self::Modelscope => "魔搭 ModelScope",
            Self::Agentrouter => "AgentRouter 到账核验",
            Self::AgentrouterClaim => "AgentRouter 自动领取",
        }
    }
    pub fn kind(self) -> &'static str {
        match self {
            Self::Workbuddy => "workbuddy-checkin",
            Self::WorkbuddyAi => "workbuddy-ai-checkin",
            Self::Xingchi => "xingchi-checkin",
            Self::Minimax => "minimax-checkin",
            Self::Modelscope => "modelscope-checkin",
            Self::Agentrouter => "agentrouter-audit-checkin",
            Self::AgentrouterClaim => "agentrouter-claim-checkin",
        }
    }
    pub fn credential(self) -> &'static str {
        match self {
            Self::Workbuddy => "workbuddy-access",
            Self::WorkbuddyAi => "workbuddy-ai-access",
            Self::Xingchi => "xingchi-access",
            Self::Minimax => "minimax-access",
            Self::Modelscope => "modelscope-access",
            Self::Agentrouter => "agentrouter-audit-access",
            Self::AgentrouterClaim => "agentrouter-claim-access",
        }
    }
    /// 计费接口的归属域名。签到请求必须以它为 `X-Domain`，否则会被网关挡成 401。
    pub fn origin(self) -> &'static str {
        match self {
            Self::Workbuddy => "https://copilot.tencent.com",
            Self::WorkbuddyAi => "https://www.workbuddy.ai",
            Self::Xingchi => "https://api.xingchiapi.com",
            Self::Minimax => crate::minimax_login::API_ORIGIN,
            Self::Modelscope => crate::modelscope::ORIGIN,
            Self::Agentrouter | Self::AgentrouterClaim => "https://agentrouter.org",
        }
    }
    /// 登录时 `X-Domain` 用的主机名（与 `origin` 不同：国内版登录域是 codebuddy.cn）。
    pub fn login_domain(self) -> &'static str {
        match self {
            Self::Workbuddy => "www.codebuddy.cn",
            Self::WorkbuddyAi => "www.workbuddy.ai",
            _ => "",
        }
    }
}
const XINGCHI: &str = "/api/v1/user/checkin";
/// MiniMax Code 签到状态 / 领取路径（签名请求，见 `minimax_login::sign`）。
const MINIMAX_STATUS: &str = "/minimax-cloud/api/v1/signin/status";
const MINIMAX_CLAIM: &str = "/minimax-cloud/api/v1/signin/claim";
const MODELSCOPE_STATUS: &str = crate::modelscope::TRANSACTIONS;
const MODELSCOPE_CLAIM: &str = crate::modelscope::LOGIN_INFO;
/// 签到触发后回读魔粒账单的重试间隔（毫秒）。账单落账不是立刻可见（参考脚本
/// 默认等 2s 再读）；这里首次立即读、失败再退避重读，总等待约 15 秒，
/// 避免「已到账却读到空账单」被误判成待核实而锁死当天。单测缩短间隔以免拖慢。
#[cfg(not(test))]
const MODELSCOPE_LEDGER_RETRY_MS: [u64; 6] = [800, 1_200, 1_800, 2_400, 3_200, 4_800];
#[cfg(test)]
const MODELSCOPE_LEDGER_RETRY_MS: [u64; 6] = [10, 10, 10, 10, 10, 10];
/// 领取请求发出后回查签到状态的重试间隔（毫秒）。领取回执成功不代表状态立刻可见，
/// 首次复查不是已签到时短退避重查，避免把「状态延迟」误判成「领取未生效」。
/// 单测缩短间隔以免拖慢套件。
#[cfg(not(test))]
const CLAIM_STATUS_RETRY_MS: [u64; 5] = [600, 1_200, 1_800, 2_400, 3_200];
#[cfg(test)]
const CLAIM_STATUS_RETRY_MS: [u64; 5] = [5, 5, 5, 5, 5];
const STATUS: &str = "/v2/billing/meter/checkin-activity-status";
const CLAIM: &str = "/v2/billing/meter/daily-checkin";
/// WorkBuddy 积分余额。注意路径**不带 `/v2`**（带 `/v2` 会 404），与签到接口不同；
/// 企业账号走 `/v2/billing/meter/get-enterprise-user-usage`（404 回退无 `/v2` 路径）。
const CREDITS: &str = "/billing/meter/get-user-resource-summary";
const ENTERPRISE_USAGE: &str = "/v2/billing/meter/get-enterprise-user-usage";

/// 计费接口要求的身份头。上游按 `X-User-Id` 定位账号、按 `X-Domain` 选后端，
/// 只带 `Authorization` 会被 openresty 直接挡成 401（实测国内与国际两版都是）。
///
/// 一份 WorkBuddy 凭据因此不止一个令牌：`{token, uid, domain}` 缺一不可。
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct WorkbuddyAuth {
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub uid: String,
    /// 计费域名，例如 `www.workbuddy.ai`。取凭据里存的那份，不回退到站点常量：
    /// 国际版账号用国内域名会被判成跨区。
    #[serde(default)]
    pub domain: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub enterprise_id: String,
    /// 刷新令牌。过期后用它换新 accessToken，用户不必重新登录。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub refresh_token: String,
    /// accessToken 到期时间（Unix 秒）。0 表示未知，按「先试再说」处理。
    #[serde(default, skip_serializing_if = "is_zero")]
    pub expires_at: i64,
    /// refreshToken 到期时间（Unix 秒）。0 表示未知。
    #[serde(default, skip_serializing_if = "is_zero")]
    pub refresh_expires_at: i64,
}

fn is_zero(v: &i64) -> bool {
    *v == 0
}

impl WorkbuddyAuth {
    /// 从凭据 payload 里取。两代格式都认：
    /// - 旧：`{"token": "..."}`（手工填的纯令牌，没有 uid/domain）
    /// - 新：`{"token","uid","domain","refresh_token",...}`（登录流程写入）
    pub fn from_payload(payload: &Value) -> Self {
        let text = |key: &str| {
            payload
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let num = |key: &str| payload.get(key).and_then(Value::as_i64).unwrap_or(0);
        Self {
            token: text("token"),
            uid: text("uid"),
            domain: text("domain"),
            enterprise_id: text("enterprise_id"),
            refresh_token: text("refresh_token"),
            expires_at: num("expires_at"),
            refresh_expires_at: num("refresh_expires_at"),
        }
    }

    /// 手工令牌（没有 uid/domain）也要能跑：此时 `X-Domain` 退回站点自己的域名。
    fn effective_domain(&self, site: Site) -> &str {
        if self.domain.is_empty() {
            site.login_domain()
        } else {
            &self.domain
        }
    }

    /// 仅用于本机和云端对照执行回执。续期不换身份时，令牌轮换不影响归属。
    pub fn receipt_account_key(&self, site: Site) -> Option<String> {
        use sha2::{Digest, Sha256};
        use std::fmt::Write;

        if !site.is_workbuddy() || !valid_uid(&self.uid) {
            return None;
        }
        // 按和请求相同的账号、站点与租户范围区分积分钱包。
        let mut hash = Sha256::new();
        hash.update(b"timerbox/workbuddy-receipt/v1");
        for part in [
            site.id(),
            self.effective_domain(site),
            &self.enterprise_id,
            &self.uid,
        ] {
            hash.update((part.len() as u64).to_be_bytes());
            hash.update(part.as_bytes());
        }
        let mut key = format!("{}:", site.id());
        // 云端与桌面使用不同版本的 sha2，摘要类型的 LowerHex 支持不一致。
        for byte in hash.finalize().iter() {
            write!(key, "{byte:02x}").expect("writing to a String cannot fail");
        }
        Some(key)
    }

    /// 距离过期还剩多少秒。`None` 表示没记过期时间。
    pub fn expires_in(&self, now: i64) -> Option<i64> {
        (self.expires_at > 0).then(|| self.expires_at - now)
    }

    /// 该刷新了：记了过期时间且剩余不足 5 分钟。
    pub fn needs_refresh(&self, now: i64) -> bool {
        self.expires_in(now).is_some_and(|left| left < 300)
    }
}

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

/// 领取请求的结果分类。
///
/// 旧实现只返回 `Option`：领取接口的 HTTP 状态与业务码被静默丢弃，复查不是已签到
/// 就一律记「待核实」并锁死当天，连「领取明确没生效」也无法重试。这里把
/// 「确定没生效」「结果不明」「授权失效」分开，调用方据此决定是否允许重试。
#[derive(Debug)]
pub enum SubmitOutcome {
    /// 复查确认今日已签到（附领取回执）。
    Done(Box<BalanceReading>),
    /// 复查明确仍是可领取：领取请求没有生效，可以安全重试。
    NotClaimed { detail: String },
    /// 领取请求已发出，但复查失败/状态未知：结果不明，不能重复提交。
    Uncertain { detail: String },
    /// 授权失效，需要重新登录。
    Auth { detail: String },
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
        Site::Agentrouter | Site::AgentrouterClaim => return State::Unknown,
        Site::Workbuddy | Site::WorkbuddyAi => ("active", "today_checked_in"),
        Site::Xingchi => {
            if data
                .get("today")
                .is_some_and(|v| v.as_str() != Some(today().as_str()))
            {
                return State::Unknown;
            }
            ("enabled", "claimed_today")
        }
        // MiniMax 的签到响应是 `{base_resp, data:{days:[...]}}`，不是这套扁平字段，
        // 由 `Api::status` 单独解析（见 `minimax_state`）。
        Site::Minimax | Site::Modelscope => return State::Unknown,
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

/// WorkBuddy 账号标识（`X-User-Id`）。
///
/// **不是数字。** 国内版实测是 UUID 形态（`2d708ec3-d2a7-4c37-8d8f-02b44bd868c1`），
/// 官方桌面端自己也是这么存的（`~/.workbuddy/auth/workbuddy-desktop.info` 的
/// `account.uid`）。早期这里按 `New-Api-User` 的经验要求纯数字，于是所有正常账号
/// 登录成功后都被判成「没有可用的用户 ID」，账号一个也加不进来。
///
/// 真正该卡的是「能不能安全地放进 HTTP 头」：非空、不过长、无空白与控制字符。
/// 字母、数字、`-`、`_` 覆盖了 UUID 与带前缀的账号标识。
pub fn valid_uid(uid: &str) -> bool {
    !uid.is_empty()
        && uid.len() <= 128
        && uid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub struct Api {
    pub site: Site,
    client: Client,
    /// 直连（或环境变量代理）连接失败时重建请求用的客户端。
    /// 桌面端注入系统代理客户端；云端执行器不设（服务器只认环境变量/直连）。
    fallback: Option<Client>,
    /// WorkBuddy 两版需要 `{token, uid, domain}` 三样才打得通，其余站点只看 `token`。
    auth: WorkbuddyAuth,
    /// 裸令牌。自持所有权：调用方常常先续期再建 `Api`，借用会让生命周期没法收敛。
    token: String,
    origin: String,
}
impl Api {
    pub fn receipt_account_key(&self) -> Option<String> {
        self.auth.receipt_account_key(self.site)
    }

    /// 魔搭凭据允许用户贴整段 Cookie：构造时统一抽成裸 `m_session_id`，后续
    /// `valid` / 请求头 / 回写都只见到规整后的令牌，其余 Cookie 字段直接丢弃。
    fn normalize(site: Site, token: &str) -> String {
        match site {
            Site::Modelscope => crate::modelscope::session_id(token),
            _ => token.to_string(),
        }
    }
    pub fn new(site: Site, client: Client, token: &str) -> Self {
        let token = Self::normalize(site, token);
        Self {
            site,
            client,
            fallback: None,
            auth: WorkbuddyAuth {
                token: token.clone(),
                ..WorkbuddyAuth::default()
            },
            token,
            origin: site.origin().to_string(),
        }
    }
    /// 带完整身份的构造。WorkBuddy 必须走这条，否则 `X-User-Id`/`X-Domain` 缺失。
    pub fn with_auth(site: Site, client: Client, token: &str, auth: WorkbuddyAuth) -> Self {
        Self {
            site,
            client,
            fallback: None,
            auth,
            token: token.to_string(),
            origin: site.origin().to_string(),
        }
    }
    /// 连接都没建立起来时改走这份客户端再试一次（与 `crate::net` 的兜底策略一致）。
    /// 只在 `is_connect` 时重试：请求尚未发到应用层，不会造成重复提交。
    pub fn with_fallback(mut self, client: Client) -> Self {
        self.fallback = Some(client);
        self
    }
    /// 把请求指向别的源。**只给测试用**：身份头与站点判定都保持不变。
    ///
    /// 生产代码一律走 [`Site::origin`]，没有任何调用点会传别的值进来 ——
    /// 这个口子存在，是为了让「请求到底带了哪些头」能在真的 HTTP 服务器上验证，
    /// 而不是靠读代码推断（那正是 401 这类问题被漏掉的方式）。
    ///
    /// `allow(dead_code)`：桌面端也编译这个文件，但只有云端的集成测试用它。
    #[doc(hidden)]
    #[allow(dead_code)]
    pub fn at_origin(mut self, origin: &str) -> Self {
        self.origin = origin.to_string();
        self
    }
    #[cfg(test)]
    pub fn mock(site: Site, token: &str, origin: &str) -> Self {
        assert!(origin.starts_with("http://127.0.0.1:"));
        let token = Self::normalize(site, token);
        Self {
            site,
            auth: WorkbuddyAuth {
                token: token.clone(),
                uid: "27".into(),
                domain: site.login_domain().to_string(),
                ..WorkbuddyAuth::default()
            },
            token,
            origin: origin.to_string(),
            fallback: None,
            client: Client::builder()
                .no_proxy()
                .timeout(std::time::Duration::from_secs(3))
                .build()
                .unwrap(),
        }
    }
    /// MiniMax 的签到请求：签名 query + 签名头。两条路径分别用 GET / POST。
    fn minimax_request(&self, client: &Client, claim: bool) -> reqwest::RequestBuilder {
        let (method, path, body) = if claim {
            (reqwest::Method::POST, MINIMAX_CLAIM, "{}")
        } else {
            (reqwest::Method::GET, MINIMAX_STATUS, "")
        };
        let (query, headers) =
            crate::minimax_login::sign(path, &self.token, body, crate::minimax_login::now_ms());
        let url = format!("{}{}?{}", self.origin, path, query);
        let mut req = client
            .request(method, url)
            .header("Accept", "application/json")
            .header("Origin", self.origin.as_str())
            .header("Referer", format!("{}/", self.origin));
        for (name, value) in headers {
            req = req.header(name, value);
        }
        if claim {
            req = req.header("Content-Type", "application/json").body("{}");
        }
        req
    }
    fn request_to(&self, client: &Client, claim: bool) -> reqwest::RequestBuilder {
        use reqwest::Method;
        if self.site == Site::Minimax {
            return self.minimax_request(client, claim);
        }
        if self.site == Site::Modelscope {
            // 魔搭用 Cookie（m_session_id）认证，不是 Bearer；status 读账单，claim 打 login/info。
            let path = if claim {
                MODELSCOPE_CLAIM
            } else {
                MODELSCOPE_STATUS
            };
            return client
                .get(format!("{}{path}", self.origin))
                // `Api::new` / `mock` 已把整段 Cookie 抽成裸令牌，这里直接拼。
                .header("Cookie", format!("m_session_id={}", self.token))
                .header("User-Agent", crate::modelscope::UA)
                .header("Accept", "application/json");
        }
        let (method, path) = match (self.site, claim) {
            (Site::Agentrouter | Site::AgentrouterClaim, _) => {
                unreachable!("核验任务只允许只读查询")
            }
            (Site::Workbuddy | Site::WorkbuddyAi, false) => (Method::POST, STATUS),
            (Site::Workbuddy | Site::WorkbuddyAi, true) => (Method::POST, CLAIM),
            (Site::Xingchi, false) => (Method::GET, XINGCHI),
            (Site::Xingchi, true) => (Method::POST, XINGCHI),
            (Site::Minimax, _) => unreachable!("MiniMax 走 minimax_request"),
            (Site::Modelscope, _) => unreachable!("魔搭走 Cookie 分支"),
        };
        let req = client
            .request(method, format!("{}{path}", self.origin))
            .bearer_auth(&self.token)
            .header("Accept", "application/json")
            .header("Content-Type", "application/json");
        if !self.site.is_workbuddy() {
            return req;
        }
        // 只带 Bearer 会被网关挡成 401：上游靠这两个头定位账号与后端。
        let req = req
            .header("User-Agent", "WorkBuddy")
            .header("X-Domain", self.auth.effective_domain(self.site));
        let req = if self.auth.uid.is_empty() {
            req
        } else {
            req.header("X-User-Id", &self.auth.uid)
        };
        if self.auth.enterprise_id.is_empty() {
            req
        } else {
            req.header("X-Enterprise-Id", &self.auth.enterprise_id)
                .header("X-Tenant-Id", &self.auth.enterprise_id)
        }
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
        if self.site.is_agent() {
            return match self.audit(&today(), &mut BalanceReading::default()).await {
                Ok(true) => State::Signed,
                Ok(false) => State::Ready,
                Err(state) => state,
            };
        }
        if !valid(&self.token) {
            return State::Auth;
        }
        let Ok(response) = self.send(false).await else {
            return State::Retry;
        };
        if self.site == Site::Minimax {
            return match response.status().as_u16() {
                401 | 403 => State::Auth,
                429 | 500..=599 => State::Retry,
                200 => response
                    .json::<Value>()
                    .await
                    .map(|v| minimax_state(&v))
                    .unwrap_or(State::Unknown),
                _ => State::Unknown,
            };
        }
        if self.site == Site::Modelscope {
            return match response.status().as_u16() {
                401 => State::Auth,
                // 403 是魔搭风控拦截，不是登录失效：不能提示用户换令牌。
                403 => State::Retry,
                429 | 500..=599 => State::Retry,
                200 => response
                    .json::<Value>()
                    .await
                    .map(|v| modelscope_state(&v))
                    .unwrap_or(State::Unknown),
                _ => State::Unknown,
            };
        }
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
    pub async fn submit_once(&self, day: &str) -> SubmitOutcome {
        if self.site.is_agent() || today() != day {
            return SubmitOutcome::Uncertain {
                detail: "签到日期已变化，未提交".into(),
            };
        }
        if self.site == Site::Modelscope {
            return match self.modelscope_submit(day).await {
                Some(reading) => SubmitOutcome::Done(Box::new(reading)),
                None => SubmitOutcome::Uncertain {
                    detail: "领取结果待核实，今天不重复提交".into(),
                },
            };
        }
        let mut reading = BalanceReading::default();
        let claim_note = match self.send(true).await {
            Ok(response) => {
                let status = response.status();
                let code = status.as_u16();
                if status.is_success() {
                    match response.json::<Value>().await {
                        Ok(body) => {
                            reading = receipt(self.site, &body);
                            claim_summary(code, &body)
                        }
                        Err(e) => format!("领取接口 HTTP {code}，响应解析失败: {e}"),
                    }
                } else {
                    let snippet = clean_snippet(&response.text().await.unwrap_or_default());
                    if snippet.is_empty() {
                        format!("领取接口 HTTP {code}")
                    } else {
                        format!("领取接口 HTTP {code}，响应: {snippet}")
                    }
                }
            }
            Err(e) => format!("领取接口请求失败: {e}"),
        };
        // 领取回执与状态可见之间可能有时差，短退避复查几次再下结论。
        let mut state = self.status().await;
        for delay in CLAIM_STATUS_RETRY_MS {
            if matches!(state, State::Signed | State::Auth) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            state = self.status().await;
        }
        if today() != day {
            return SubmitOutcome::Uncertain {
                detail: format!("{claim_note}；签到日期已变化，未确认领取结果"),
            };
        }
        match state {
            State::Signed => SubmitOutcome::Done(Box::new(reading)),
            State::Ready => SubmitOutcome::NotClaimed {
                detail: format!("{claim_note}；复查仍为未签到，稍后重试"),
            },
            State::Inactive => SubmitOutcome::NotClaimed {
                detail: format!("{claim_note}；签到活动未开放"),
            },
            State::Auth => SubmitOutcome::Auth {
                detail: format!("{claim_note}；{}", State::Auth.detail()),
            },
            State::Retry | State::Unknown => SubmitOutcome::Uncertain {
                detail: format!("{claim_note}；{}，今天不重复提交", state.detail()),
            },
        }
    }

    /// 魔搭签到：claim 响应只有身份信息，到账金额与结论都以魔粒账单为准。
    ///
    /// 账单存在落账延迟，读一次为空不能立刻判失败（调用方会把 `None` 记成
    /// 「结果待核实」，当天不再重试）。这里按 [`MODELSCOPE_LEDGER_RETRY_MS`]
    /// 退避重读，确认到账才返回。
    async fn modelscope_submit(&self, day: &str) -> Option<BalanceReading> {
        let response = self.send(true).await.ok()?;
        if !response.status().is_success() {
            return None;
        }
        let body = response.json::<Value>().await.ok()?;
        if !crate::modelscope::envelope_ok(&body) {
            return None;
        }
        let mut reading = self.modelscope_ledger(day).await;
        for delay in MODELSCOPE_LEDGER_RETRY_MS {
            if reading.is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
            reading = self.modelscope_ledger(day).await;
        }
        reading
    }

    /// 读一次魔粒账单：`day` 当天有签到规则的 EARN 记录就返回回执（金额记魔粒）。
    async fn modelscope_ledger(&self, day: &str) -> Option<BalanceReading> {
        if today() != day {
            return None;
        }
        let check = self.send(false).await.ok()?;
        if !check.status().is_success() {
            return None;
        }
        let ledger = check.json::<Value>().await.ok()?;
        if !crate::modelscope::envelope_ok(&ledger) {
            return None;
        }
        let amount = crate::modelscope::daily_amount(&ledger, day)?;
        let reward = Reward::from_value(&serde_json::json!(amount), Unit::Magicube);
        let mut reading = BalanceReading {
            reward,
            ..Default::default()
        };
        // 额外读数失败不改变账单已经确认的签到结论。
        if let Some(snapshot) = self.balance_snapshot().await {
            reading.available_magicubes = snapshot.available_magicubes;
            reading.after_at = snapshot.after_at;
        }
        (today() == day).then_some(reading)
    }

    /// 只查当前授权的余额。这里不能走登录、续期或签到接口。
    pub async fn balance_snapshot(&self) -> Option<BalanceReading> {
        let mut reading = BalanceReading::default();
        match self.site {
            Site::Workbuddy | Site::WorkbuddyAi => {
                reading.credits = Some(crate::readings::CreditsReading::at_now(
                    self.credits_left().await?,
                ));
            }
            Site::Modelscope | Site::Xingchi => {
                let url = if self.site == Site::Modelscope {
                    // 官方 OpenAPI 只接收 API Token。测试源始终使用本机 mock。
                    if !self.token.starts_with("ms-") {
                        return None;
                    }
                    let origin = if self.origin == crate::modelscope::ORIGIN {
                        "https://modelscope.cn"
                    } else {
                        &self.origin
                    };
                    format!("{origin}/openapi/v1/magicubes/balance")
                } else {
                    format!("{}/api/v1/user/profile", self.origin)
                };
                let body: Value = self
                    .client
                    .get(url)
                    .bearer_auth(&self.token)
                    .timeout(std::time::Duration::from_secs(6))
                    .send()
                    .await
                    .ok()?
                    .error_for_status()
                    .ok()?
                    .json()
                    .await
                    .ok()?;
                if self.site == Site::Modelscope {
                    if body["success"] != true {
                        return None;
                    }
                    reading.available_magicubes = Some(
                        body["data"]["available_balance"]
                            .as_f64()
                            .filter(|n| *n >= 0.0)?,
                    );
                } else {
                    if body["code"] != 0 {
                        return None;
                    }
                    reading.remaining_quota =
                        Some(body["data"]["balance"].as_f64().filter(|n| *n >= 0.0)?);
                }
                reading.after_at = Some(crate::readings::sample_time());
            }
            Site::Agentrouter | Site::AgentrouterClaim => {
                self.agent_profile(&mut reading).await.ok()?;
                reading.after?;
            }
            Site::Minimax => return None,
        }
        Some(reading)
    }

    /// 已签到时回读当日奖励，供展示「今日签到到账 X 魔粒」。
    ///
    /// 魔搭没有独立签到按钮，`status()` 判已签到靠的就是账单里有当日签到记录；
    /// 但状态只返回枚举，金额被丢掉了。桌面与云端执行器在进入「已签到」分支后
    /// 调这个方法补一次只读回查，不会重复提交。其它站点维持原口径。
    pub async fn signed_reward(&self, day: &str) -> Option<BalanceReading> {
        if self.site != Site::Modelscope {
            return None;
        }
        self.modelscope_ledger(day).await
    }

    /// 尝试读取 WorkBuddy 积分余额，写入 `reading` 的 `credits` 字段。失败时不改
    /// 变 `reading`，也不影响签到结论——余额只是「尽力而为」的只读附加信息。
    pub async fn capture_credits(&self, reading: &mut BalanceReading) {
        if let Some(remaining) = self.credits_left().await {
            reading.credits = Some(crate::readings::CreditsReading::at_now(remaining));
        }
    }

    /// 读取 WorkBuddy 积分余额（只读，尽力而为）。成功返回 `Some(剩余积分)`；
    /// 401/403、网络错误、业务码非 0 或响应形状不符时返回 `None`，不改变签到结论。
    ///
    /// 总数：优先服务端给的 `data.TotalCredits`；没有时按 `CreditGroups`（或
    /// `Packages`）里的积分条目求和，`credit` / `credits` 两种单位都认。
    /// 带 `enterprise_id` 的企业账号：`get-enterprise-user-usage` 的 `limitNum - credit`
    /// （个人接口的企业账号 `Packages` 为空，会误报 0）。
    pub async fn credits_left(&self) -> Option<f64> {
        if !self.site.is_workbuddy() || !valid(&self.token) {
            return None;
        }
        let body = if !self.auth.enterprise_id.is_empty() {
            self.credits_enterprise().await?
        } else {
            self.credits_summary().await?
        };
        parse_credits_remaining(&body)
    }

    /// 发一个空的 JSON POST 并取回 JSON。连接失败时按与签到接口相同的策略
    /// 改用备用客户端再试一次；任何非 2xx 都返回 `None`。
    async fn credits_post(&self, client: &reqwest::Client, path: &str) -> Option<Value> {
        let build = |client: &reqwest::Client| {
            let req = client
                .post(format!("{}{path}", self.origin))
                .bearer_auth(&self.token)
                .header("Accept", "application/json")
                .header("Content-Type", "application/json")
                .header("User-Agent", "WorkBuddy")
                .header("X-IDE-Type", "WorkBuddy")
                .header("X-IDE-Name", "WorkBuddy")
                .header("X-IDE-Version", "5.5.2")
                .header("X-Product", "WorkBuddy")
                .header("X-Domain", self.auth.effective_domain(self.site))
                .header("X-User-Id", &self.auth.uid)
                .body("{}");
            if self.auth.enterprise_id.is_empty() {
                req
            } else {
                req.header("X-Enterprise-Id", &self.auth.enterprise_id)
                    .header("X-Tenant-Id", &self.auth.enterprise_id)
            }
        };
        let response = match build(client).send().await {
            Err(e) if e.is_connect() => match &self.fallback {
                Some(backup) => build(backup).send().await.ok()?,
                None => return None,
            },
            other => other.ok()?,
        };
        if !response.status().is_success() {
            return None;
        }
        response.json().await.ok()
    }

    async fn credits_summary(&self) -> Option<Value> {
        self.credits_post(&self.client, CREDITS).await
    }

    async fn credits_enterprise(&self) -> Option<Value> {
        let body = self.credits_post(&self.client, ENTERPRISE_USAGE).await?;
        let has_data = body.get("data").is_some_and(Value::is_object);
        if body.get("code").and_then(Value::as_i64) == Some(0) && has_data {
            Some(body)
        } else {
            // 部分环境的网页路径不带 /v2 前缀，首条失败时回退一次。
            self.credits_post(&self.client, "/billing/meter/get-enterprise-user-usage")
                .await
        }
    }
}

/// 单个数值字段：字符串（可能带长尾小数）或数字都认，有限且非负才算有效。
fn credit_amount(v: &Value) -> Option<f64> {
    v.as_str()
        .map(|s| s.trim().parse::<f64>().ok())
        .unwrap_or_else(|| v.as_f64())
        .filter(|v| v.is_finite() && *v >= 0.0)
}

/// `credit` 与 `credits` 都算积分单位：国际版的平台奖励分组回的是单数 `credit`，
/// 只认复数的老实现会把整组余额丢掉（实测 624.81 被算成 374.81）。
fn is_credit_unit(unit: &str) -> bool {
    unit.is_empty() || unit.eq_ignore_ascii_case("credit") || unit.eq_ignore_ascii_case("credits")
}

/// 按 `CycleRemainCapacity` 求和一组积分条目；单位不是积分的条目跳过。
fn sum_credit_entries(list: &[Value]) -> Option<f64> {
    let mut total = 0.0f64;
    for entry in list {
        let unit = entry
            .get("CapacityUnit")
            .and_then(Value::as_str)
            .unwrap_or("credits");
        if !is_credit_unit(unit) {
            continue;
        }
        let remain = entry.get("CycleRemainCapacity").and_then(credit_amount)?;
        total += remain;
    }
    Some(total)
}

/// 解析积分余额响应。
/// - 总和：优先 `data.TotalCredits`（服务端算好的总余额），其次 `CreditGroups` 求和，
///   再次 `Packages` 求和（两者都认 `credit` / `credits` 单位）
/// - 企业：`data.limitNum - data.credit`（或 `limit_num - used_num`）；`-1` 表示不限量
fn parse_credits_remaining(body: &Value) -> Option<f64> {
    let code = body.get("code").and_then(Value::as_i64)?;
    if code != 0 && code != 200 {
        return None;
    }
    let data = body.get("data")?;
    if let Some(total) = data.get("TotalCredits").and_then(credit_amount) {
        return Some(total);
    }
    if let Some(groups) = data.get("CreditGroups").and_then(Value::as_array) {
        return sum_credit_entries(groups);
    }
    if let Some(packages) = data.get("Packages").and_then(Value::as_array) {
        return sum_credit_entries(packages);
    }
    // 企业用量：优先 limitNum/credit，其次 limit_num/used_num
    let num = |a: &str, b: &str| {
        data.get(a)
            .or_else(|| data.get(b))
            .and_then(|v| {
                v.as_str()
                    .map(|s| s.trim().parse::<f64>().ok())
                    .unwrap_or_else(|| v.as_f64())
            })
            .filter(|v| v.is_finite())
    };
    let limit = num("limitNum", "limit_num")?;
    let used = num("credit", "used_num").unwrap_or(0.0);
    if limit < 0.0 {
        return None;
    }
    Some((limit - used).max(0.0))
}

/// 领取接口回执摘要：只保留 HTTP 状态、业务码与消息，便于定位失败原因；
/// 不记录令牌或整段响应原文。
fn claim_summary(status: u16, body: &Value) -> String {
    let code = body
        .get("code")
        .or_else(|| body.pointer("/base_resp/status_code"));
    let message = body
        .get("message")
        .or_else(|| body.get("msg"))
        .or_else(|| body.pointer("/base_resp/status_msg"))
        .and_then(Value::as_str)
        .map(clean_snippet)
        .filter(|m| !m.is_empty());
    match (code, message) {
        (Some(code), Some(message)) => {
            format!("领取接口 HTTP {status}，code={code}，message={message}")
        }
        (Some(code), None) => format!("领取接口 HTTP {status}，code={code}"),
        (None, Some(message)) => format!("领取接口 HTTP {status}，message={message}"),
        (None, None) => format!("领取接口 HTTP {status}"),
    }
}

/// 去掉控制字符并截断到 120 字，避免把整页 HTML 或换行塞进运行详情。
fn clean_snippet(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = cleaned.trim();
    let mut out: String = trimmed.chars().take(120).collect();
    if trimmed.chars().count() > 120 {
        out.push('…');
    }
    out
}

// 状态接口中的 amount 是活动配置，不能据此判定本次领取数额。
fn receipt(site: Site, body: &Value) -> BalanceReading {
    let mut result = BalanceReading::default();
    let data = &body["data"];
    if site == Site::Minimax {
        // MiniMax 的包络是 {base_resp:{status_code}, data:{claim_result, points}}，
        // 没有顶层 code。base_resp 非 0 视为未领取到。
        if body["base_resp"]["status_code"].as_i64().unwrap_or(0) != 0 {
            return result;
        }
        // claim_result: 1=本次领取成功 2=今日已领过（幂等）；points 是本次奖励积分。
        return match data["claim_result"].as_i64() {
            Some(1) => {
                result.reward = Reward::from_value(&data["points"], Unit::Credit);
                result
            }
            _ => result,
        };
    }
    if body["code"] != 0 || flag(&data["already_claimed"]) == Some(true) {
        return result;
    }
    match site {
        Site::Workbuddy | Site::WorkbuddyAi => {
            result.delayed = flag(&data["credit_delayed"]) == Some(true);
            if !result.delayed {
                result.reward = Reward::from_value(&data["credit"], Unit::Credit);
            }
        }
        Site::Agentrouter | Site::AgentrouterClaim => return result,
        Site::Xingchi => {
            result.reward = Reward::from_value(&data["amount"], Unit::Quota);
            result.remaining_quota = data["new_balance"].as_f64().filter(|n| *n >= 0.0);
            result.after_at = result
                .remaining_quota
                .map(|_| crate::readings::sample_time());
        }
        Site::Minimax | Site::Modelscope => {}
    }
    result
}

/// 魔搭签到状态解析（读魔粒账单，不触发签到）。
///
/// - `Success`/`Code` 信封不通过 → Unknown（未提交）。
/// - 当日有 `daily_active` / `aliyun_bindlogin` 的 EARN 记录 → Signed。
/// - 账单正常但当日没有签到记录 → Ready（可签到）。
fn modelscope_state(body: &Value) -> State {
    if !crate::modelscope::envelope_ok(body) {
        return State::Unknown;
    }
    let rows = crate::modelscope::data_of(body).and_then(|data| data["records"].as_array());
    // 即使金额缺失，也不能把已有签到记录当成尚未签到并再次提交。
    let day = today();
    if rows.is_some_and(|rows| {
        rows.iter()
            .any(|row| crate::modelscope::is_daily_reward(row, &day))
    }) {
        State::Signed
    } else {
        State::Ready
    }
}

/// MiniMax 签到状态解析（`GET signin/status` 的响应）。
///
/// - `base_resp.status_code` 非 0：`1022100011` → Auth（登录态失效），其余 Unknown。
///   `invalid timezone_id` 这类业务错误就落在这里 —— 请求必须带 `timezone_id`。
/// - `data.days` 必须是非空数组；找 `is_today == true` 的那项：
///   `status == 3` 已领取（Signed），`status == 2` 可领取（Ready），`status == 4` 不可用（Inactive）。
///   `status == 1` 是未来天数；旧版协议曾拿它表示未领取，这里兼容放行（claim 幂等，
///   服务端会裁决），免得老账号初始化时被拦住。
///   面板为空 / 找不到今日项 → Inactive（活动未开启或结构异常，不提交）。
fn minimax_state(body: &Value) -> State {
    if let Some(code) = body["base_resp"]["status_code"].as_i64()
        && code != 0
    {
        return if code == crate::minimax_login::SESSION_INVALID_CODE {
            State::Auth
        } else {
            State::Unknown
        };
    }
    let Some(days) = body["data"]["days"].as_array() else {
        return State::Unknown;
    };
    if days.is_empty() {
        return State::Inactive;
    }
    let Some(today) = days
        .iter()
        .find(|d| d.get("is_today").and_then(Value::as_bool) == Some(true))
    else {
        return State::Inactive;
    };
    match today.get("status").and_then(Value::as_i64) {
        Some(3) => State::Signed,
        // 2 = 可领取（现行协议）；1 = 未来天数，旧版当未领取，兼容放行
        Some(1) | Some(2) => State::Ready,
        Some(4) => State::Inactive,
        _ => State::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workbuddy_receipt_key_follows_the_billing_identity() {
        let auth = WorkbuddyAuth {
            uid: "account-1".into(),
            enterprise_id: "team-1".into(),
            ..Default::default()
        };
        let site = Site::Workbuddy;
        let key = auth.receipt_account_key(site).unwrap();
        let (prefix, digest) = key.split_once(':').unwrap();
        assert_eq!(prefix, site.id());
        assert_eq!(digest.len(), 64);
        let rotated = WorkbuddyAuth {
            token: "rotated-token".into(),
            refresh_token: "rotated-refresh".into(),
            domain: site.login_domain().into(),
            ..auth.clone()
        };
        assert_eq!(
            rotated.receipt_account_key(site).as_deref(),
            Some(key.as_str())
        );
        for changed in [
            WorkbuddyAuth {
                uid: "account-2".into(),
                ..auth.clone()
            },
            WorkbuddyAuth {
                enterprise_id: "team-2".into(),
                ..auth.clone()
            },
            WorkbuddyAuth {
                domain: "another.example.org".into(),
                ..auth.clone()
            },
        ] {
            assert_ne!(
                changed.receipt_account_key(site).as_deref(),
                Some(key.as_str())
            );
        }
        assert_ne!(
            auth.receipt_account_key(Site::WorkbuddyAi).as_deref(),
            Some(key.as_str())
        );
        assert!(auth.receipt_account_key(Site::Xingchi).is_none());
        assert!(WorkbuddyAuth::default().receipt_account_key(site).is_none());
    }
    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    async fn serve(app: Router) -> (String, tokio::task::JoinHandle<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (origin, server)
    }

    /// 守卫：WorkBuddy 的 uid 是 UUID，不是数字。
    ///
    /// 曾经按 New-Api-User 的经验要求纯数字，导致所有正常账号登录后都报
    /// 「账号信息里没有可用的用户 ID」，一个账号也加不进来。这条测试锁住
    /// 「UUID 必须通过、带空白或路径字符必须拒绝」。
    #[test]
    fn workbuddy_uid_accepts_uuid_not_only_digits() {
        // 官方桌面端 `account.uid` 的真实形态
        assert!(valid_uid("2d708ec3-d2a7-4c37-8d8f-02b44bd868c1"));
        // 数字仍然通过（早期手工填的旧凭据）
        assert!(valid_uid("330100630898"));
        // 空、空白、控制字符、路径字符都要拒：前者是缺字段，后者会被拼进 HTTP 头
        assert!(!valid_uid(""));
        assert!(!valid_uid(" 12"));
        assert!(!valid_uid("12\n"));
        assert!(!valid_uid("../../evil"));
        assert!(!valid_uid(&"1".repeat(129)));
    }

    /// 星驰（sub2api）真实响应的回归锁。
    ///
    /// 下列 JSON 是 2026-12-16 在真实账号上抓到的原文，不是照文档编的。
    /// 之前这些字段只存在于推断里，字段名一漂移，用户看到的就是「每天签到失败」
    /// 而没有任何指向性 —— 所以把真实报文钉在这里。
    #[test]
    fn xingchi_real_responses() {
        // GET /api/v1/user/checkin（未签到）
        // 报文里的 today 必须用当天日期：parse 会核对它和今天是否一致，
        // 写死某一天的话，第二天这条测试就会因为「跨天」判 Unknown。
        let day = today();
        let ready = json!({
            "code": 0, "message": "success",
            "data": {"enabled": true, "amount": 300, "claimed_today": false,
                     "today": day, "last_checkin_date": "2026-12-15",
                     "total_count": 10, "total_amount": 3000}
        });
        // 复用 parse 的日期一致性判定：today 与当天不符时必须是 Unknown
        assert_eq!(parse(Site::Xingchi, &ready), State::Ready);

        // POST 成功：data.amount 是本次奖励，状态挂在 data.status 下
        let claimed = json!({
            "code": 0, "message": "success",
            "data": {"amount": 300, "new_balance": 3292.0557516,
                     "status": {"enabled": true, "amount": 300, "claimed_today": true,
                                "today": "2026-12-16", "last_checkin_date": "2026-12-16",
                                "total_count": 11, "total_amount": 3300,
                                "next_claim_at": "2026-12-17T00:00:00+08:00"}}
        });
        // 注意：parse 看的是顶层 data，不是 data.status —— 顶层没有 claimed_today，
        // 所以 POST 的返回**不能**直接当状态用，必须回查 GET（submit_once 正是这么做的）。
        assert_eq!(parse(Site::Xingchi, &claimed), State::Unknown);
        let r = receipt(Site::Xingchi, &claimed).reward.expect("应记到 300");
        assert_eq!(r.amount.as_u64(), Some(300));
        let reading = receipt(Site::Xingchi, &claimed);
        assert_eq!(reading.remaining_quota, Some(3292.0557516));
        assert!(reading.after_at.is_some());
        assert!(reading.after.is_none());
        for (value, expected) in [
            (json!(0), Some(0.0)),
            (json!(null), None),
            (json!(-1), None),
            (json!("invalid"), None),
        ] {
            let body = json!({"code":0,"data":{"amount":300,"new_balance":value}});
            let reading = receipt(Site::Xingchi, &body);
            assert_eq!(reading.remaining_quota, expected);
            assert_eq!(reading.after_at.is_some(), expected.is_some());
            assert!(reading.reward.is_some());
        }
        let failed = json!({"code":409,"data":{"amount":300,"new_balance":123}});
        assert_eq!(receipt(Site::Xingchi, &failed), BalanceReading::default());

        // 重复领取：HTTP 409 + reason，不能算成一次成功领取
        let dup = json!({"code": 409, "message": "already checked in today",
                         "reason": "CHECKIN_ALREADY_CLAIMED"});
        assert!(receipt(Site::Xingchi, &dup).reward.is_none());

        // 跨天：服务端 today 不是今天时不能凭旧报文判 Ready/Signed
        let stale = json!({"code": 0, "data": {"enabled": true, "claimed_today": false,
                                               "today": "2000-01-01"}});
        assert_eq!(parse(Site::Xingchi, &stale), State::Unknown);
    }

    #[test]
    fn credits_summary_and_enterprise_shapes() {
        // 个人：各积分包 CycleRemainCapacity 求和，字符串与数字都认；非 credits 单位不计
        let body = json!({"code":0,"data":{"Packages":[
            {"CycleRemainCapacity":"123.45","CapacityUnit":"credits"},
            {"CycleRemainCapacity":76.55,"CapacityUnit":"credits"},
            {"CycleRemainCapacity":999,"CapacityUnit":"tokens"}
        ]}});
        assert_eq!(parse_credits_remaining(&body), Some(200.0));
        // 没有任何包 = 0 积分，不是「读不到」
        assert_eq!(
            parse_credits_remaining(&json!({"code":0,"data":{"Packages":[]}})),
            Some(0.0)
        );
        // 企业：limitNum - credit；-1 表示不限量，无法给出剩余数
        assert_eq!(
            parse_credits_remaining(&json!({"code":0,"data":{"limitNum":1000,"credit":250}})),
            Some(750.0)
        );
        assert_eq!(
            parse_credits_remaining(&json!({"code":0,"data":{"limitNum":-1,"credit":0}})),
            None
        );
        // 业务码非 0 或形状不符：读不到，不能报 0
        assert_eq!(
            parse_credits_remaining(&json!({"code":11128,"msg":"blocked"})),
            None
        );
        assert_eq!(parse_credits_remaining(&json!({"code":0,"data":{}})), None);

        // 国际版真实形状：服务端 TotalCredits 是权威总和，优先采用
        let intl = json!({"code":0,"data":{
            "TotalCredits":"624.809999999999999999999999999999999998",
            "CreditGroups":[
                {"CycleRemainCapacity":"100","CapacityUnit":"credits","Kind":"plan_base"},
                {"CycleRemainCapacity":"524.81","CapacityUnit":"credit","Kind":"benefit"}
            ],
            "Packages":[
                {"CycleRemainCapacity":"250","CapacityUnit":"credit"},
                {"CycleRemainCapacity":"100","CapacityUnit":"credits"},
                {"CycleRemainCapacity":"274.81","CapacityUnit":"credits"}
            ]
        }});
        let got = parse_credits_remaining(&intl).expect("应读出总余额");
        assert!(
            (got - 624.81).abs() < 1e-9,
            "TotalCredits 应优先，实际 {got}"
        );

        // 没有 TotalCredits 时按 CreditGroups 求和：单数 credit 单位不能漏
        let groups_only = json!({"code":0,"data":{"CreditGroups":[
            {"CycleRemainCapacity":"100","CapacityUnit":"credits"},
            {"CycleRemainCapacity":"524.81","CapacityUnit":"credit"}
        ]}});
        assert_eq!(parse_credits_remaining(&groups_only), Some(624.81));

        // 只剩 Packages 时单数 credit 也要计入（曾把国际版 624.81 读成 374.81）
        let packages_only = json!({"code":0,"data":{"Packages":[
            {"CycleRemainCapacity":"250","CapacityUnit":"credit"},
            {"CycleRemainCapacity":"100","CapacityUnit":"credits"},
            {"CycleRemainCapacity":"274.81","CapacityUnit":"credits"}
        ]}});
        assert_eq!(parse_credits_remaining(&packages_only), Some(624.81));

        // TotalCredits 是空串/非法值时回落到分组求和，不能报读不到
        let bad_total = json!({"code":0,"data":{
            "TotalCredits":"",
            "CreditGroups":[{"CycleRemainCapacity":"12.5","CapacityUnit":"credit"}]
        }});
        assert_eq!(parse_credits_remaining(&bad_total), Some(12.5));
    }

    #[test]
    fn only_confirmed_claim_fields_count() {
        let delayed = receipt(
            Site::Workbuddy,
            &json!({"code":0,"data":{"credit_delayed":true,"credit":10}}),
        );
        assert!(delayed.delayed && delayed.reward.is_none());
        for body in [
            json!({"code":409,"data":{"amount":100}}),
            json!({"code":0,"data":{"total_amount":45}}),
            json!({"code":0,"data":{"amount":-1}}),
        ] {
            assert!(receipt(Site::Xingchi, &body).reward.is_none());
        }
        let zero = receipt(Site::Workbuddy, &json!({"code":0,"data":{"credit":0}}));
        assert_eq!(zero.reward.unwrap().amount.as_u64(), Some(0));
    }
    /// MiniMax 状态解析的真实响应形状（2026-12-19 按协议与参考脚本构造）。
    #[test]
    fn minimax_status_and_receipt() {
        // 可领取：is_today 的 status=2，未来天仍是 1
        let ready = json!({
            "base_resp": {"status_code": 0, "status_msg": "success"},
            "data": {"days": [
                {"day_no": 1, "status": 1, "points": 400, "is_today": false},
                {"day_no": 2, "status": 2, "points": 400, "is_today": true},
                {"day_no": 3, "status": 1, "points": 400, "is_today": false}
            ]}
        });
        assert_eq!(minimax_state(&ready), State::Ready);
        // 旧版协议把「未领取」记为 status=1，仍要当作可领取，避免老账号初始化被拦
        let legacy_ready = json!({
            "base_resp": {"status_code": 0},
            "data": {"days": [{"is_today": true, "status": 1}]}
        });
        assert_eq!(minimax_state(&legacy_ready), State::Ready);
        // 已领取：status=3
        let signed = json!({
            "base_resp": {"status_code": 0},
            "data": {"days": [{"day_no": 2, "status": 3, "points": 400, "is_today": true}]}
        });
        assert_eq!(minimax_state(&signed), State::Signed);
        // 登录态失效业务码
        let expired = json!({"base_resp": {"status_code": 1022100011}, "data": {}});
        assert_eq!(minimax_state(&expired), State::Auth);
        // 业务码非 0 其它值：Unknown（不提交）。这里包含缺 timezone_id 时的
        // invalid timezone_id —— 修复前初始化就卡在这条上，报「无法确认今日状态」。
        assert_eq!(
            minimax_state(&json!({"base_resp": {"status_code": 500}, "data": {}})),
            State::Unknown
        );
        assert_eq!(
            minimax_state(&json!({
                "base_resp": {"status_code": 10001, "status_msg": "invalid timezone_id"},
                "data": {}
            })),
            State::Unknown
        );
        // 面板为空 / 无今日项 / 未知 status：都不提交
        assert_eq!(
            minimax_state(&json!({"base_resp": {"status_code": 0}, "data": {"days": []}})),
            State::Inactive
        );
        assert_eq!(
            minimax_state(&json!({
                "base_resp": {"status_code": 0},
                "data": {"days": [{"is_today": false, "status": 1}]}
            })),
            State::Inactive
        );
        // status=4 该日不发积分，不提交；其余未知值也不提交
        assert_eq!(
            minimax_state(&json!({
                "base_resp": {"status_code": 0},
                "data": {"days": [{"is_today": true, "status": 4}]}
            })),
            State::Inactive
        );
        assert_eq!(
            minimax_state(&json!({
                "base_resp": {"status_code": 0},
                "data": {"days": [{"is_today": true, "status": 9}]}
            })),
            State::Unknown
        );

        // claim 回执：claim_result=1 记本次奖励；=2（幂等已领）不记奖励
        let today = today();
        let claimed = json!({
            "base_resp": {"status_code": 0},
            "data": {"claim_result": 1, "points": 400, "day_no": 2, "streak_days": 2}
        });
        let r = receipt(Site::Minimax, &claimed)
            .reward
            .expect("应记到 400 积分");
        assert_eq!(r.amount.as_u64(), Some(400));
        assert_eq!(r.unit, Unit::Credit);
        let already = json!({
            "base_resp": {"status_code": 0},
            "data": {"claim_result": 2, "points": 400, "day_no": 2}
        });
        assert!(receipt(Site::Minimax, &already).reward.is_none());
        // base_resp 非 0 / 缺 claim_result：不记奖励
        assert!(receipt(Site::Minimax, &json!({"base_resp": {"status_code": 1}, "data": {"claim_result": 1, "points": 400}})).reward.is_none());
        assert!(
            receipt(
                Site::Minimax,
                &json!({"base_resp": {"status_code": 0}, "data": {}})
            )
            .reward
            .is_none()
        );
        let _ = today;
    }

    #[tokio::test]
    async fn manual_balance_reads_only_the_profile_or_wallet() {
        let app = Router::new()
            .route(
                "/api/v1/user/profile",
                get(|| async { Json(json!({"code":0,"data":{"balance":0.25}})) }),
            )
            .route(
                "/api/user/self",
                get(|| async {
                    Json(json!({"success":true,"data":{"id":42,"quota":0,"used_quota":150000}}))
                }),
            )
            .route(
                CREDITS,
                post(|| async { Json(json!({"code":0,"data":{"TotalCredits":42.5}})) }),
            )
            .route(
                "/openapi/v1/magicubes/balance",
                get(|| async { Json(json!({"success":true,"data":{"total_balance":12}})) }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let star = Api::mock(Site::Xingchi, "test", &origin)
            .balance_snapshot()
            .await
            .unwrap();
        assert_eq!(star.remaining_quota, Some(0.25));
        assert!(star.reward.is_none());
        let agent = Api::mock(Site::AgentrouterClaim, "42:test", &origin)
            .balance_snapshot()
            .await
            .unwrap();
        assert_eq!(agent.after.unwrap().quota, 0);
        assert_eq!(agent.used_quota, Some(150000));
        assert!(
            Api::mock(Site::Agentrouter, "43:test", &origin)
                .balance_snapshot()
                .await
                .is_none()
        );
        assert!(
            Api::mock(Site::Modelscope, "ms-test", &origin)
                .balance_snapshot()
                .await
                .is_none()
        );
        for site in [Site::Workbuddy, Site::WorkbuddyAi] {
            let wb = Api::mock(site, "test", &origin)
                .balance_snapshot()
                .await
                .unwrap();
            assert_eq!(wb.credits.unwrap().remaining, 42.5);
            assert!(wb.reward.is_none());
        }
        server.abort();
    }

    /// 真 HTTP 守卫：魔搭用 Cookie 认证、status 只读账单、claim 打 login/info，
    /// 403 判风控（Retry）而不是登录失效，到账金额从账单回读；粘贴整段 Cookie
    /// 时只抽出 `m_session_id` 外发；账单落账延迟时重读而不是立刻判失败。
    #[tokio::test]
    async fn modelscope_http_claim_uses_cookie_and_reads_ledger() {
        let day = today();
        let claimed = Arc::new(AtomicBool::new(false));
        let cookies = Arc::new(Mutex::new(Vec::<String>::new()));
        let paths = Arc::new(Mutex::new(Vec::<String>::new()));
        let risk = Arc::new(AtomicBool::new(false));
        // claim 后前 `delayed` 次读账单返回空：模拟落账可见延迟，必须重读才能拿到。
        let delayed = Arc::new(AtomicUsize::new(0));

        let (c1, p1, k1, d1) = (
            cookies.clone(),
            paths.clone(),
            claimed.clone(),
            delayed.clone(),
        );
        let ledger_day = day.clone();
        let risk_ledger = risk.clone();
        let ledger = get(move |headers: HeaderMap| {
            let (c, p, k, d, r) = (
                c1.clone(),
                p1.clone(),
                k1.clone(),
                d1.clone(),
                risk_ledger.clone(),
            );
            async move {
                c.lock()
                    .unwrap()
                    .push(headers["cookie"].to_str().unwrap_or("").to_string());
                p.lock().unwrap().push("ledger".into());
                if r.load(Ordering::SeqCst) {
                    return (StatusCode::FORBIDDEN, Json(json!({"Success":false})));
                }
                if k.load(Ordering::SeqCst) {
                    let left = d.load(Ordering::SeqCst);
                    if left > 0 {
                        d.store(left - 1, Ordering::SeqCst);
                        return (
                            StatusCode::OK,
                            Json(json!({"Success":true,"Data":{"records":[]}})),
                        );
                    }
                    (
                        StatusCode::OK,
                        Json(json!({"Success":true,"Data":{"records":[
                            {"type":"EARN","gmt_created":format!("{ledger_day} 08:00:00"),
                             "rule_key":"daily_active","total_amount":200}
                        ]}})),
                    )
                } else {
                    (
                        StatusCode::OK,
                        Json(json!({"Success":true,"Data":{"records":[]}})),
                    )
                }
            }
        });
        let (c2, p2, k2, r2, d2) = (
            cookies.clone(),
            paths.clone(),
            claimed.clone(),
            risk.clone(),
            delayed.clone(),
        );
        let login = get(move |headers: HeaderMap| {
            let (c, p, k, r, d) = (c2.clone(), p2.clone(), k2.clone(), r2.clone(), d2.clone());
            async move {
                c.lock()
                    .unwrap()
                    .push(headers["cookie"].to_str().unwrap_or("").to_string());
                p.lock().unwrap().push("login".into());
                if r.load(Ordering::SeqCst) {
                    (StatusCode::FORBIDDEN, Json(json!({"Success":false})))
                } else {
                    k.store(true, Ordering::SeqCst);
                    // 第一次回读账单为空，第二次才看到签到记录
                    d.store(1, Ordering::SeqCst);
                    (
                        StatusCode::OK,
                        Json(json!({"Success":true,"Data":{"NickName":"tester"}})),
                    )
                }
            }
        });
        let app = Router::new()
            .route(
                "/openapi/v1/magicubes/balance",
                get(|headers: HeaderMap| async move {
                    assert_eq!(headers["authorization"], "Bearer ms-abc123");
                    assert!(!headers.contains_key("cookie"));
                    Json(json!({"success":true,"data":{"available_balance":0,"total_balance":200}}))
                }),
            )
            .route("/openapi/v1/magicubes/transactions", ledger)
            .route("/api/v1/users/login/info", login);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        // 粘贴整段 Cookie：其余字段（csrf_token 等）不得外发
        let api = Api::mock(
            Site::Modelscope,
            "Cookie: m_session_id=ms-abc123; csrf_token=dropme",
            &origin,
        );
        // 未签到：status 只读账单（不触发 login），判 Ready
        assert_eq!(api.status().await, State::Ready);
        assert_eq!(paths.lock().unwrap().as_slice(), ["ledger"]);
        assert_eq!(
            cookies.lock().unwrap().as_slice(),
            ["m_session_id=ms-abc123"]
        );

        // claim：打 login/info 触发；第一次账单为空，重读确认到账并记金额
        let SubmitOutcome::Done(reading) = api.submit_once(&day).await else {
            panic!("应确认到账");
        };
        assert_eq!(
            reading.reward.as_ref().unwrap().amount.as_f64(),
            Some(200.0)
        );
        assert_eq!(
            paths.lock().unwrap().as_slice(),
            ["ledger", "login", "ledger", "ledger"]
        );
        assert!(
            cookies
                .lock()
                .unwrap()
                .iter()
                .all(|c| c == "m_session_id=ms-abc123")
        );
        assert_eq!(api.status().await, State::Signed);

        // 已签到分支也要能回读到当日魔粒，否则界面只显示「已签到」没有金额
        let signed = api.signed_reward(&day).await.expect("已签到应回读到金额");
        assert_eq!(signed.available_magicubes, Some(0.0));
        let reward = signed.reward.expect("应记到 200 魔粒");
        assert_eq!(reward.amount.as_f64(), Some(200.0));
        assert_eq!(reward.unit, Unit::Magicube);

        // 403 风控：状态判 Retry，不是 Auth（不能提示用户换令牌）
        risk.store(true, Ordering::SeqCst);
        assert_eq!(api.status().await, State::Retry);
        server.abort();
    }

    /// 真 HTTP 守卫：领取接口的结果必须分开归类。
    ///
    /// 背景：2026-12-24 WorkBuddy 国际版领取耗时 12.7 秒后只记「结果待核实」并锁死当天，
    /// 领取接口的 HTTP 状态与业务码被静默丢弃，事后无法判断是失败还是延迟。
    #[tokio::test]
    async fn workbuddy_claim_delay_is_retried_until_signed() {
        let day = today();
        let claimed = Arc::new(AtomicBool::new(false));
        let lag = Arc::new(AtomicUsize::new(0));
        let status_calls = Arc::new(AtomicUsize::new(0));
        let (c1, l1, s1) = (claimed.clone(), lag.clone(), status_calls.clone());
        let status = post(move |headers: HeaderMap| {
            let (c, l, s) = (c1.clone(), l1.clone(), s1.clone());
            async move {
                assert_eq!(headers["x-domain"].to_str().unwrap(), "www.workbuddy.ai");
                assert_eq!(headers["x-user-id"].to_str().unwrap(), "27");
                s.fetch_add(1, Ordering::SeqCst);
                let signed = c.load(Ordering::SeqCst) && {
                    let left = l.load(Ordering::SeqCst);
                    if left > 0 {
                        l.store(left - 1, Ordering::SeqCst);
                        false
                    } else {
                        true
                    }
                };
                Json(json!({"code":0,"data":{"active":true,"today_checked_in":signed}}))
            }
        });
        let (c2, l2) = (claimed.clone(), lag.clone());
        let claim = post(move || {
            let (c, l) = (c2.clone(), l2.clone());
            async move {
                c.store(true, Ordering::SeqCst);
                // 领取成功，但状态晚一拍才可见
                l.store(1, Ordering::SeqCst);
                Json(json!({"code":0,"data":{"credit":75}}))
            }
        });
        let app = Router::new()
            .route("/v2/billing/meter/checkin-activity-status", status)
            .route("/v2/billing/meter/daily-checkin", claim);
        let (origin, server) = serve(app).await;

        let api = Api::mock(Site::WorkbuddyAi, "wb-token", &origin);
        let SubmitOutcome::Done(reading) = api.submit_once(&day).await else {
            panic!("状态延迟一拍也应重查确认到账");
        };
        let reward = reading.reward.expect("应记到 75 积分");
        assert_eq!(reward.amount.as_f64(), Some(75.0));
        assert_eq!(reward.unit, Unit::Credit);
        assert_eq!(
            status_calls.load(Ordering::SeqCst),
            2,
            "首次复查未签 + 一次重查"
        );
        server.abort();
    }

    #[tokio::test]
    async fn workbuddy_claim_not_effective_is_not_claimed_with_code() {
        let day = today();
        let status_calls = Arc::new(AtomicUsize::new(0));
        let s = status_calls.clone();
        let status = post(move || {
            let s = s.clone();
            async move {
                s.fetch_add(1, Ordering::SeqCst);
                Json(json!({"code":0,"data":{"active":true,"today_checked_in":false}}))
            }
        });
        let claim = post(|| async { Json(json!({"code":12345,"message":"今日领取失败"})) });
        let app = Router::new()
            .route("/v2/billing/meter/checkin-activity-status", status)
            .route("/v2/billing/meter/daily-checkin", claim);
        let (origin, server) = serve(app).await;

        let api = Api::mock(Site::WorkbuddyAi, "wb-token", &origin);
        let SubmitOutcome::NotClaimed { detail } = api.submit_once(&day).await else {
            panic!("复查仍可领取应归为未生效，可重试");
        };
        assert!(detail.contains("HTTP 200"), "{detail}");
        assert!(detail.contains("code=12345"), "{detail}");
        assert!(detail.contains("今日领取失败"), "{detail}");
        assert_eq!(
            status_calls.load(Ordering::SeqCst),
            1 + CLAIM_STATUS_RETRY_MS.len(),
            "首次复查 + 按重试间隔逐次重查"
        );
        server.abort();
    }

    #[tokio::test]
    async fn workbuddy_claim_unknown_status_stays_uncertain() {
        let day = today();
        let claim = post(|| async { Json(json!({"code":0,"data":{"credit":75}})) });
        let status =
            post(|| async { (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"code":500}))) });
        let app = Router::new()
            .route("/v2/billing/meter/checkin-activity-status", status)
            .route("/v2/billing/meter/daily-checkin", claim);
        let (origin, server) = serve(app).await;

        let api = Api::mock(Site::WorkbuddyAi, "wb-token", &origin);
        let SubmitOutcome::Uncertain { detail } = api.submit_once(&day).await else {
            panic!("复查读不到状态应归为结果不明");
        };
        assert!(detail.contains("HTTP 200"), "{detail}");
        assert!(detail.contains("今天不重复提交"), "{detail}");
        server.abort();
    }

    #[tokio::test]
    async fn workbuddy_claim_auth_failure_is_reported() {
        let day = today();
        let claim = post(|| async {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"code":401,"message":"unauthorized"})),
            )
        });
        let status = post(|| async { (StatusCode::UNAUTHORIZED, Json(json!({"code":401}))) });
        let app = Router::new()
            .route("/v2/billing/meter/checkin-activity-status", status)
            .route("/v2/billing/meter/daily-checkin", claim);
        let (origin, server) = serve(app).await;

        let api = Api::mock(Site::WorkbuddyAi, "wb-token", &origin);
        let SubmitOutcome::Auth { detail } = api.submit_once(&day).await else {
            panic!("授权失效应单独归类");
        };
        assert!(detail.contains("HTTP 401"), "{detail}");
        assert!(detail.contains("授权不可用"), "{detail}");
        server.abort();
    }

    #[test]
    fn modelscope_state_and_receipt() {
        let day = today();
        let rec = |rule: &str, amt: i64| {
            json!({"type":"EARN","gmt_created":format!("{day} 08:00:00"),
                   "rule_key":rule,"total_amount":amt})
        };
        // 账单里今日有签到规则 → Signed；只有点赞 → Ready（点赞不算签到）
        let signed = json!({"Success":true,"Data":{"records":[
            rec("daily_active", 200), rec("aliyun_bindlogin", 50)]}});
        assert_eq!(modelscope_state(&signed), State::Signed);
        let mut missing = signed.clone();
        missing["Data"]["records"][0]["total_amount"] = Value::Null;
        assert_eq!(modelscope_state(&missing), State::Signed);
        assert_eq!(crate::modelscope::daily_amount(&missing, &day), None);
        let ready = json!({"Success":true,"Data":{"records":[rec("interaction_like", 2)]}});
        assert_eq!(modelscope_state(&ready), State::Ready);
        // 信封失败：Unknown（不提交）。账单信封正常但无 records：今日无签到记录 → Ready。
        assert_eq!(modelscope_state(&json!({"Code":500})), State::Unknown);
        assert_eq!(
            modelscope_state(&json!({"Success":true,"Data":{}})),
            State::Ready
        );
        // 跨日记录不算今日签到
        let yesterday = json!({"Success":true,"Data":{"records":[
            json!({"type":"EARN","gmt_created":"2000-01-01 08:00:00","rule_key":"daily_active","total_amount":200})]}});
        assert_eq!(modelscope_state(&yesterday), State::Ready);
        // 回执金额从账单取，单位必须是魔搭自己的「魔粒」，不能混成积分
        let reading = BalanceReading {
            reward: crate::modelscope::daily_amount(&signed, &day)
                .and_then(|a| Reward::from_value(&serde_json::json!(a), Unit::Magicube)),
            ..BalanceReading::default()
        };
        let reward = reading.reward.expect("应记到 250 魔粒");
        assert_eq!(reward.amount.as_f64(), Some(250.0));
        assert_eq!(reward.unit, Unit::Magicube);
    }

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
