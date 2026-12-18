//! WorkBuddy 官方登录与令牌续期，两端共用。
//!
//! 用户不该去浏览器 F12 里翻访问令牌 —— 官方桌面端自己也不是这么做的。它的流程是
//! **后端发 state、前端轮询取结果**，没有回调地址，也不需要拿到 code 再换：
//!
//! ```text
//! ① POST {origin}/v2/plugin/auth/state?platform={platform}
//!    → {state, authUrl}        authUrl 里带着刚生成的 state
//! ② 用户在浏览器里打开 authUrl 登录（真实浏览器，不是我们的 webview）
//! ③ GET  {origin}/v2/plugin/auth/token?state=…      code 11217 = 还没登完
//!    → {accessToken, refreshToken, domain, expiresIn, refreshExpiresIn}
//! ④ GET  {origin}/v2/plugin/login/account?state=…   code 12151 = 还没登完
//!    → {uid, enterpriseId, type, name, email, domain}
//! ```
//!
//! ③④ 都成功才算登录完成。拿到的东西正好补上计费接口要的三样：令牌、`X-User-Id`、
//! `X-Domain`（见 [`crate::daily::WorkbuddyAuth`]）。
//!
//! 续期走 `POST {origin}/v2/plugin/auth/token/refresh`，带 `X-Refresh-Token`；
//! 上游会轮换两份令牌，所以每次刷新后都必须把新的存回去。
//!
//! 协议细节来自三个独立实现（`aimod-cc/Agent2API`、`Javis603/token-monitor`、
//! `88lin/workbuddy-auto-signin`）以及本机对 `auth/state`、`auth/token` 的实测。

use anyhow::{Context, Result, bail};
use serde::Serialize;
use serde_json::Value;

use crate::daily::{Site, WorkbuddyAuth};

/// 待登录中的 code。上游用这两个数字表示「用户还没在页面上完成」。
const TOKEN_PENDING: i64 = 11217;
const ACCOUNT_PENDING: i64 = 12151;
/// 上游用这两个表示 HTTP 层面就成功（`0` 是常见值，`200` 也见过）。
fn ok_code(code: i64) -> bool {
    code == 0 || code == 200
}

/// 登录域。计费域（`Site::origin`）与登录域不是同一个：
/// 国内版登录在 `www.codebuddy.cn`，计费在 `copilot.tencent.com`。
pub fn login_origin(site: Site) -> Option<&'static str> {
    match site {
        Site::Workbuddy => Some("https://www.codebuddy.cn"),
        Site::WorkbuddyAi => Some("https://www.workbuddy.ai"),
        _ => None,
    }
}

/// `platform` 查询参数。两个版本必须各用各的，用错会签出另一个区的账号。
fn platform(site: Site) -> Option<&'static str> {
    match site {
        Site::Workbuddy => Some("workbuddy"),
        Site::WorkbuddyAi => Some("workbuddy-ai"),
        _ => None,
    }
}

/// 国内版要求在 `auth/state` 上带桌面端 UA，上游按它决定给哪个登录入口。
const DESKTOP_UA: &str = "WorkBuddy/5.9.3";

/// 登录会话：拿到 state 与要打开的地址。
#[derive(Clone, Debug, Serialize)]
pub struct LoginStart {
    pub state: String,
    pub url: String,
}

/// 登录成功的结果：凭证 + 展示用的身份。
#[derive(Clone, Debug, Serialize)]
pub struct LoginDone {
    pub auth: WorkbuddyAuth,
    /// 昵称/邮箱，只用于界面显示
    pub name: String,
    pub email: String,
    /// `personal` / `enterprise` / `ultimate` / `exclusive`
    pub account_type: String,
}

/// 轮询状态。`Pending` 时调用方隔一两秒再问一次。
#[derive(Clone, Debug)]
pub enum Poll {
    Pending,
    Done(Box<LoginDone>),
}

/// 校验上游给的 authUrl：必须落在该区的允许域名上，且 state / platform 与我们发的一致。
///
/// 不校验就等于把一个「上游可指定的任意 URL」交给系统浏览器打开 —— 那是一个
/// 可以被中间人换成钓鱼页的入口。
fn validate_url(raw: &str, state: &str, site: Site) -> Result<String> {
    let origin = login_origin(site).context("这个站点不支持登录")?;
    let platform = platform(site).context("这个站点不支持登录")?;
    let url = url::Url::parse(raw).context("登录地址不合法")?;
    // 按区隔离：国内版只会落在 codebuddy.cn / workbuddy.cn，国际版只会落在
    // workbuddy.ai。混在一起放行会让「国际版账号被引到国内登录页」也通过校验，
    // 用户会拿国内站点登录出一个完全不同区的账号。
    let allowed: &[&str] = match site {
        Site::Workbuddy => &[
            "https://www.codebuddy.cn",
            "https://www.workbuddy.cn",
            origin,
        ],
        Site::WorkbuddyAi => &["https://www.workbuddy.ai", origin],
        _ => bail!("这个站点不支持登录"),
    };
    if !url.scheme().eq("https")
        || !allowed.contains(&url.origin().ascii_serialization().as_str())
        || url.path() != "/login"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
    {
        bail!("登录地址不在允许范围内");
    }
    if url.search_params_count("state") != 1 || url.search_params_count("platform") != 1 {
        bail!("登录地址参数不合法");
    }
    let params: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
    if params.get("state").map(String::as_str) != Some(state)
        || params.get("platform").map(String::as_str) != Some(platform)
    {
        bail!("登录地址与本次会话不匹配");
    }
    Ok(url.to_string())
}

/// 小工具：同名参数出现了几次（防重复参数绕过校验）。
/// 集成测试入口。这个校验是安全边界，不能只在单元测试里覆盖 ——
/// 单独暴露一个只读函数，而不是为了测试放宽 `validate_url` 的可见性。
#[doc(hidden)]
pub fn validate_login_url_for_tests(raw: &str, state: &str, site: Site) -> Result<String> {
    validate_url(raw, state, site)
}

trait CountParam {
    fn search_params_count(&self, key: &str) -> usize;
}
impl CountParam for url::Url {
    fn search_params_count(&self, key: &str) -> usize {
        self.query_pairs().filter(|(k, _)| k == key).count()
    }
}

fn text_field(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// 令牌形状校验：非空、长度合理、不含空白与控制字符。
fn valid_secret(s: &str) -> bool {
    !s.is_empty() && s.len() <= 65536 && s.bytes().all(|b| b.is_ascii_graphic())
}

/// 第一步：申请 state 与登录地址。只读，不创建任何本地状态。
pub async fn start(client: &reqwest::Client, site: Site) -> Result<LoginStart> {
    let origin = login_origin(site).context("这个站点不支持登录")?;
    let platform = platform(site).context("这个站点不支持登录")?;
    let mut req = client
        .post(format!("{origin}/v2/plugin/auth/state?platform={platform}"))
        .header("Accept", "application/json")
        .header("Content-Type", "application/json")
        .body("{}");
    // 国内版靠这个 UA 选 WorkBuddy 的登录入口；国际版不需要，带上反而多余。
    if site == Site::Workbuddy {
        req = req.header("User-Agent", DESKTOP_UA);
    }
    let body: Value = req
        .send()
        .await
        .context("无法连接登录服务")?
        .json()
        .await
        .context("登录服务返回的不是 JSON")?;
    let code = body.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if !ok_code(code) {
        bail!("登录服务拒绝了请求（code {code}）");
    }
    let data = body.get("data").context("登录服务没有返回会话信息")?;
    let state = text_field(data, "state");
    if !valid_secret(&state) {
        bail!("登录服务返回的会话标识不合法");
    }
    let url = validate_url(&text_field(data, "authUrl"), &state, site)?;
    Ok(LoginStart { state, url })
}

/// 把上游的 `expiresIn`（相对秒数）换成绝对时间戳。
fn deadline(v: &Value, absolute: &str, relative: &str, now: i64) -> i64 {
    if let Some(at) = v.get(absolute).and_then(Value::as_i64)
        && at > 0
    {
        return at;
    }
    match v.get(relative).and_then(Value::as_i64) {
        Some(secs) if secs > 0 => now + secs,
        _ => 0,
    }
}

fn parse_auth(site: Site, data: &Value, now: i64) -> Result<WorkbuddyAuth> {
    let token = text_field(data, "accessToken");
    if !valid_secret(&token) {
        bail!("登录结果里没有可用的访问令牌");
    }
    let refresh_token = text_field(data, "refreshToken");
    if !valid_secret(&refresh_token) {
        bail!("登录结果里没有续期令牌");
    }
    let domain = {
        let d = text_field(data, "domain");
        if d.is_empty() {
            site.login_domain().to_string()
        } else {
            d
        }
    };
    Ok(WorkbuddyAuth {
        token,
        uid: String::new(),
        domain,
        enterprise_id: String::new(),
        refresh_token,
        expires_at: deadline(data, "expiresAt", "expiresIn", now),
        refresh_expires_at: deadline(data, "refreshExpiresAt", "refreshExpiresIn", now),
    })
}

/// 第三步：取令牌。用户还没登完时返回 [`Poll::Pending`]。
///
/// 只读：不落盘、不改凭据。调用方在拿到 [`LoginDone`] 之后再统一保存。
pub async fn poll(client: &reqwest::Client, site: Site, state: &str) -> Result<Poll> {
    let origin = login_origin(site).context("这个站点不支持登录")?;
    poll_at(client, site, state, origin).await
}

/// [`poll`] 的实际实现，origin 可注入。
///
/// 分开的理由：`poll` 里「上游返回账号信息 → 解析 uid」这段是本模块唯一一条
/// **失败过**的路径（uid 曾被误判成必须是纯数字，导致所有账号都加不进来），
/// 而在此之前它没有任何测试真的跑过一遍 —— 只测了 URL 校验、过期时间这些旁支。
/// 起一个真的 HTTP 服务把这条路径走完，才能挡住同类回归。
async fn poll_at(client: &reqwest::Client, site: Site, state: &str, origin: &str) -> Result<Poll> {
    let now = chrono::Utc::now().timestamp();
    let body: Value = client
        .get(format!("{origin}/v2/plugin/auth/token"))
        .query(&[("state", state)])
        .header("Accept", "application/json")
        .send()
        .await
        .context("无法连接登录服务")?
        .json()
        .await
        .context("登录服务返回的不是 JSON")?;
    let code = body.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code == TOKEN_PENDING {
        return Ok(Poll::Pending);
    }
    if !ok_code(code) {
        bail!("登录未完成或已失效（code {code}）");
    }
    let data = body.get("data").context("登录服务没有返回令牌")?;
    let mut auth = parse_auth(site, data, now)?;

    // 第四步：用刚拿到的令牌读身份。没有 uid 就没法调计费接口，所以这一步不能省。
    let account: Value = client
        .get(format!("{origin}/v2/plugin/login/account"))
        .query(&[("state", state)])
        .header("Accept", "application/json")
        .header("Authorization", format!("Bearer {}", auth.token))
        .header("X-Domain", &auth.domain)
        // 这三个是“本次请求不要按这些维度过滤”的开关，取账号信息时必须带上，
        // 否则上游会因为缺少维度而返回空。
        .header("X-No-User-Id", "true")
        .header("X-No-Enterprise-Id", "true")
        .header("X-No-Department-Info", "true")
        .send()
        .await
        .context("无法连接登录服务")?
        .json()
        .await
        .context("登录服务返回的不是 JSON")?;
    let acode = account.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if acode == ACCOUNT_PENDING {
        // 令牌已发但账号信息还没就绪：下一轮再取。令牌先留着，别丢。
        return Ok(Poll::Pending);
    }
    if !ok_code(acode) {
        bail!("无法读取账号信息（code {acode}）");
    }
    let acc = account.get("data").context("登录服务没有返回账号信息")?;
    let uid = text_field(acc, "uid");
    if !crate::daily::valid_uid(&uid) {
        bail!("账号信息里的用户 ID 格式不正确（uid={uid:?}）");
    }
    auth.uid = uid;
    auth.enterprise_id = text_field(acc, "enterpriseId");
    let account_type = {
        let t = text_field(acc, "type");
        if t.is_empty() {
            text_field(acc, "accountType")
        } else {
            t
        }
    };
    let name = {
        let n = text_field(acc, "name");
        if n.is_empty() {
            text_field(acc, "nickname")
        } else {
            n
        }
    };
    Ok(Poll::Done(Box::new(LoginDone {
        auth,
        name,
        email: text_field(acc, "email"),
        account_type,
    })))
}

/// 续期。上游会同时轮换 accessToken 与 refreshToken，返回的 [`WorkbuddyAuth`]
/// 必须整份覆盖旧值 —— 只更新 accessToken 会让下一轮续期用失效的 refreshToken。
pub async fn refresh(
    client: &reqwest::Client,
    site: Site,
    auth: &WorkbuddyAuth,
) -> Result<WorkbuddyAuth> {
    let origin = login_origin(site).context("这个站点不支持续期")?;
    refresh_at(client, site, origin, auth).await
}

/// [`refresh`] 的实际实现，`origin` 可注入（邮件/测试把续期地址指向本地 mock）。
#[doc(hidden)]
pub async fn refresh_at(
    client: &reqwest::Client,
    site: Site,
    origin: &str,
    auth: &WorkbuddyAuth,
) -> Result<WorkbuddyAuth> {
    if auth.refresh_token.is_empty() {
        bail!("没有续期令牌，需要重新登录");
    }
    if auth.uid.is_empty() {
        bail!("凭据缺少用户 ID，需要重新登录");
    }
    let now = chrono::Utc::now().timestamp();
    if auth.refresh_expires_at > 0 && auth.refresh_expires_at <= now {
        bail!("续期令牌已过期，需要重新登录");
    }
    let mut req = client
        .post(format!("{origin}/v2/plugin/auth/token/refresh"))
        .header("Accept", "application/json")
        .header("Authorization", format!("Bearer {}", auth.token))
        .header("X-Refresh-Token", &auth.refresh_token)
        .header("X-Auth-Refresh-Source", "plugin")
        .header("X-Domain", &auth.domain)
        .header("X-User-Id", &auth.uid)
        .body("{}");
    if !auth.enterprise_id.is_empty() {
        req = req
            .header("X-Enterprise-Id", &auth.enterprise_id)
            .header("X-Tenant-Id", &auth.enterprise_id);
    }
    let response = req.send().await.context("无法连接续期服务")?;
    if matches!(response.status().as_u16(), 401 | 403) {
        bail!("续期被拒绝，需要重新登录");
    }
    let body: Value = response.json().await.context("续期服务返回的不是 JSON")?;
    let code = body.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if body.get("error").and_then(Value::as_str) == Some("invalid_grant") {
        bail!("续期令牌已失效，需要重新登录");
    }
    if !ok_code(code) {
        bail!("续期失败（code {code}）");
    }
    let data = body.get("data").context("续期服务没有返回令牌")?;
    let mut next = parse_auth(site, data, now)?;
    // 身份不变，沿用旧的；上游若给了新的就以它为准。
    next.uid = {
        let uid = text_field(data, "uid");
        if uid.is_empty() {
            auth.uid.clone()
        } else {
            uid
        }
    };
    next.enterprise_id = {
        let e = text_field(data, "enterpriseId");
        if e.is_empty() {
            auth.enterprise_id.clone()
        } else {
            e
        }
    };
    if next.domain.is_empty() {
        next.domain = auth.domain.clone();
    }
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 把 `poll_at` 跑通的假上游：`auth/token` 直接发令牌，`login/account` 回账号。
    ///
    /// 这是本模块**唯一一条真正走完登录成功路径**的测试。在此之前，uid 被写成
    /// 「必须是纯数字」，而四个已有测试没有一个会执行到那段代码 —— 于是 bug
    /// 一路进了发布版，用户点「登录」只能看到「账号信息里没有可用的用户 ID」。
    async fn fake_upstream(account: Value) -> String {
        use axum::extract::State;
        use axum::routing::get;
        use axum::{Json, Router};
        use std::sync::Arc;

        let app = Router::new()
            .route(
                "/v2/plugin/auth/token",
                get(|| async {
                    Json(serde_json::json!({
                        "code": 0,
                        "data": {
                            "accessToken": "access-token",
                            "refreshToken": "refresh-token",
                            "domain": "www.workbuddy.cn",
                            "expiresIn": 3600,
                            "refreshExpiresIn": 86400,
                        }
                    }))
                }),
            )
            .route(
                "/v2/plugin/login/account",
                get(
                    |State(acc): State<Arc<Value>>, headers: axum::http::HeaderMap| async move {
                        // 取账号信息必须带 Bearer，否则说明调用顺序坏了
                        assert_eq!(headers["authorization"], "Bearer access-token");
                        Json(acc.as_ref().clone())
                    },
                ),
            )
            .with_state(Arc::new(account));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        origin
    }

    /// 真实 uid 是 UUID，登录必须成功。
    ///
    /// 取值来自官方桌面端 `~/.workbuddy/auth/workbuddy-desktop.info` 的
    /// `account.uid`，不是编出来的。曾经这里要求纯数字，于是所有正常账号都
    /// 在登录最后一步失败。
    #[tokio::test]
    async fn login_succeeds_with_uuid_uid() {
        let origin = fake_upstream(serde_json::json!({
            "code": 0,
            "data": {
                "uid": "2d708ec3-d2a7-4c37-8d8f-02b44bd868c1",
                "nickname": "阿岩",
                "email": "me@example.org",
                "type": "personal",
            }
        }))
        .await;
        let poll = poll_at(&reqwest::Client::new(), Site::Workbuddy, "st", &origin)
            .await
            .expect("UUID 形态的 uid 必须被接受");
        let Poll::Done(done) = poll else {
            panic!("上游已返回账号信息，不该是 Pending");
        };
        assert_eq!(done.auth.uid, "2d708ec3-d2a7-4c37-8d8f-02b44bd868c1");
        assert_eq!(done.auth.token, "access-token");
        assert_eq!(done.auth.refresh_token, "refresh-token");
        assert_eq!(done.auth.domain, "www.workbuddy.cn");
        assert_eq!(done.name, "阿岩");
        assert_eq!(done.account_type, "personal");
    }

    /// 数字 uid 仍然要能用（早期手工填的旧凭据走的是这条）。
    #[tokio::test]
    async fn login_still_accepts_numeric_uid() {
        let origin = fake_upstream(serde_json::json!({
            "code": 0,
            "data": {"uid": "330100630898", "type": "personal"}
        }))
        .await;
        let poll = poll_at(&reqwest::Client::new(), Site::Workbuddy, "st", &origin)
            .await
            .expect("数字 uid 必须继续可用");
        assert_eq!(poll_uid(poll), "330100630898");
    }

    /// 真的缺 uid 时才报错，且错误要说清是格式问题。
    #[tokio::test]
    async fn missing_uid_is_reported() {
        let origin = fake_upstream(serde_json::json!({
            "code": 0,
            "data": {"type": "personal"}
        }))
        .await;
        let err = poll_at(&reqwest::Client::new(), Site::Workbuddy, "st", &origin)
            .await
            .expect_err("没有 uid 必须失败");
        assert!(
            format!("{err:#}").contains("用户 ID"),
            "错误提示要指向用户 ID，实际是：{err:#}"
        );
    }

    fn poll_uid(poll: Poll) -> String {
        match poll {
            Poll::Done(done) => done.auth.uid,
            Poll::Pending => panic!("不该是 Pending"),
        }
    }

    #[test]
    fn url_must_match_state_and_platform() {
        let ok = "https://www.workbuddy.ai/login?platform=workbuddy-ai&state=abc";
        assert!(validate_url(ok, "abc", Site::WorkbuddyAi).is_ok());
        // 国内版实测会返回 workbuddy.cn 或 codebuddy.cn，两个都得放行
        for cn in [
            "https://www.workbuddy.cn/login?platform=workbuddy&state=abc",
            "https://www.codebuddy.cn/login?platform=workbuddy&state=abc",
        ] {
            assert!(validate_url(cn, "abc", Site::Workbuddy).is_ok(), "{cn}");
        }
        // state 不同
        assert!(validate_url(ok, "other", Site::WorkbuddyAi).is_err());
        // 换域名就是钓鱼
        let evil = "https://evil.example.com/login?platform=workbuddy-ai&state=abc";
        assert!(validate_url(evil, "abc", Site::WorkbuddyAi).is_err());
        // 明文
        let http = "http://www.workbuddy.ai/login?platform=workbuddy-ai&state=abc";
        assert!(validate_url(http, "abc", Site::WorkbuddyAi).is_err());
        // 重复 state
        let dup = "https://www.workbuddy.ai/login?platform=workbuddy-ai&state=abc&state=x";
        assert!(validate_url(dup, "abc", Site::WorkbuddyAi).is_err());
        // 路径不对
        let path = "https://www.workbuddy.ai/admin?platform=workbuddy-ai&state=abc";
        assert!(validate_url(path, "abc", Site::WorkbuddyAi).is_err());
        // 带端口
        let port = "https://www.workbuddy.ai:8443/login?platform=workbuddy-ai&state=abc";
        assert!(validate_url(port, "abc", Site::WorkbuddyAi).is_err());
        // 跨区：国际版不该被引到国内登录页（会登出另一个区的账号）
        let cross = "https://www.codebuddy.cn/login?platform=workbuddy-ai&state=abc";
        assert!(validate_url(cross, "abc", Site::WorkbuddyAi).is_err());
    }

    #[test]
    fn cn_login_origin_is_codebuddy() {
        assert_eq!(
            login_origin(Site::Workbuddy),
            Some("https://www.codebuddy.cn")
        );
        assert_eq!(
            login_origin(Site::WorkbuddyAi),
            Some("https://www.workbuddy.ai")
        );
        assert_eq!(login_origin(Site::Xingchi), None);
        assert_eq!(platform(Site::Workbuddy), Some("workbuddy"));
        assert_eq!(platform(Site::WorkbuddyAi), Some("workbuddy-ai"));
    }

    #[test]
    fn expiry_uses_whichever_field_is_present() {
        let now = 1_000;
        assert_eq!(
            deadline(
                &serde_json::json!({"expiresIn": 60}),
                "expiresAt",
                "expiresIn",
                now
            ),
            1_060
        );
        assert_eq!(
            deadline(
                &serde_json::json!({"expiresAt": 5_000}),
                "expiresAt",
                "expiresIn",
                now
            ),
            5_000
        );
        assert_eq!(
            deadline(&serde_json::json!({}), "expiresAt", "expiresIn", now),
            0
        );
    }

    #[test]
    fn refresh_window_is_five_minutes() {
        let mut auth = WorkbuddyAuth {
            token: "t".into(),
            uid: "1".into(),
            domain: "www.workbuddy.ai".into(),
            ..WorkbuddyAuth::default()
        };
        // 没记过期时间：不主动刷（先试再说，401 再刷）
        assert!(!auth.needs_refresh(1_000));
        auth.expires_at = 1_000 + 600;
        assert!(!auth.needs_refresh(1_000));
        auth.expires_at = 1_000 + 120;
        assert!(auth.needs_refresh(1_000));
        auth.expires_at = 999;
        assert!(auth.needs_refresh(1_000));
    }

    #[test]
    fn token_shape_is_checked() {
        assert!(valid_secret("abc123"));
        assert!(!valid_secret(""));
        assert!(!valid_secret("a b"));
        assert!(!valid_secret("a\nb"));
    }
}
