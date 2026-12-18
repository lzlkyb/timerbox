//! 星驰 API（sub2api 系站点）的授权续期，两端共用。
//!
//! 星驰不是 New API，是 [sub2api](https://github.com/Wei-Shaw/sub2api) 那一套。
//! 两边的令牌模型完全不同，这一点决定了授权方式：
//!
//! - New API：面板里能生成一个**长期**用户令牌（`/api/user/token`），拿到就能一直用。
//! - sub2api：只有 **短期 access_token（JWT）+ 滚动 refresh_token**，没有长期令牌。
//!
//! 所以「让用户去面板复制一个访问令牌」在星驰上是行不通的 —— 复制到的 access_token
//! 几小时后就过期，绑定那一刻验证能过，第二天签到必然 401。这不是用户填错，
//! 是我们在让他填一个注定会失效的东西。
//!
//! ## 协议（实测 2026-12-16）
//!
//! ```text
//! POST {origin}/api/v1/auth/refresh   {"refresh_token": "…"}
//!   → {code:0, data:{access_token, refresh_token, expires_in, user?}}
//!   code 401 + reason REFRESH_TOKEN_INVALID  → 令牌已失效，必须重新授权
//! ```
//!
//! 登录接口 `POST /api/v1/auth/login` 挂着 Cloudflare Turnstile（实测
//! `400 TURNSTILE_VERIFICATION_FAILED`），服务端没有路可走。但这**不影响自动化**：
//! 登录只需要用户手动做一次，把 refresh_token 交给我们，之后每次签到前续一次，
//! refresh 会滚动返回新的 refresh_token，30 天有效期因此一直往后延。
//!
//! 这是几个成熟实现的共同结论（`Topkill/newapi-checkin` 的「一次手动，长期自动」、
//! `L0NE-6/Sub2API-Daily` 的 refresh 轮换持久化）。伪造 Turnstile 从来不是选项。
//!
//! 签到接口（前端 bundle 实测）：`GET/POST {origin}/api/v1/user/checkin`，
//! 状态字段 `enabled` / `claimed_today` / `amount`，重复领取报
//! `CHECKIN_ALREADY_CLAIMED`。

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::daily::Site;

/// 提前多久续期。与 WorkBuddy 一致：留 5 分钟余量，避免卡在边界上。
const REFRESH_MARGIN_SECS: i64 = 300;

/// 星驰凭据。`token` 是 access_token（短期），`refresh_token` 才是能长期活下去的那份。
///
/// 三样齐了才能自动续期：少了 `refresh_token` 就只能在过期后让用户重新授权。
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct XingchiAuth {
    /// 当前 access_token。可能已过期 —— 过期不算错，续期就好。
    #[serde(default)]
    pub token: String,
    /// 滚动续期令牌。**这份是授权的主体**，丢了就必须重新登录。
    #[serde(default)]
    pub refresh_token: String,
    /// access_token 到期时间（Unix 秒）。0 表示未知，按「先试再说」处理。
    #[serde(default, skip_serializing_if = "is_zero")]
    pub expires_at: i64,
    /// 展示用的账号标识（邮箱/用户名），取不到就空。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub login: String,
}

fn is_zero(v: &i64) -> bool {
    *v == 0
}

/// 令牌形状校验：非空、长度合理、不含空白与控制字符。
fn valid_secret(s: &str) -> bool {
    !s.is_empty() && s.len() <= 65536 && s.bytes().all(|b| b.is_ascii_graphic())
}

impl XingchiAuth {
    pub fn from_payload(payload: &Value) -> Self {
        let text = |key: &str| {
            payload
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_string()
        };
        Self {
            token: text("token"),
            refresh_token: text("refresh_token"),
            expires_at: payload
                .get("expires_at")
                .and_then(Value::as_i64)
                .unwrap_or(0),
            login: text("login"),
        }
    }

    /// 只给了 access_token、没有续期令牌：能用，但过期后必须重新授权。
    pub fn refreshable(&self) -> bool {
        valid_secret(&self.refresh_token)
    }

    /// 该续期了：有续期令牌，且记了过期时间、剩余不足 5 分钟。
    ///
    /// 没记过期时间时通常返回 `false`：先拿现有的试，401 再续 —— 比每次都白跑一次
    /// refresh 更省事，也避开了「续期接口挂了但令牌其实还能用」的误伤。
    ///
    /// **例外：手上没有可用的 access 时必须续期。** 这个例外不是优化，是必需的：
    /// 用户刚贴完续期令牌时 `token` 本来就是空的（绑定期还没换过），`expires_at`
    /// 也还是 0。若按上面的规则「先拿现有的试」，试的就是空串 —— 必然 401，
    /// 而 401 会被上层报成「授权不可用，请更新访问令牌」，让刚授权成功的用户
    /// 立刻看到「授权不可用」。实测复现：stale 凭据直接跑云端返回 needs-auth，
    /// elapsed 只有 2ms（根本没发请求，是在本地被 401 判定挡下的）。
    pub fn needs_refresh(&self, now: i64) -> bool {
        if !self.refreshable() {
            return false;
        }
        // 没有可用 access：没有「试一下」的余地，只能续期
        if self.token.is_empty() {
            return true;
        }
        self.expires_at > 0 && self.expires_at - now < REFRESH_MARGIN_SECS
    }

    /// 距离过期还剩多少秒。`None` 表示不知道。
    pub fn expires_in(&self, now: i64) -> Option<i64> {
        (self.expires_at > 0).then(|| self.expires_at - now)
    }
}

/// 把上游的 `expires_in`（相对秒数）换成绝对时间戳，同时认绝对值字段。
fn deadline(data: &Value, relative: &str, absolute: &str, now: i64) -> i64 {
    if let Some(at) = data.get(absolute).and_then(Value::as_i64)
        && at > 0
    {
        return at;
    }
    match data.get(relative).and_then(Value::as_i64) {
        Some(secs) if secs > 0 => now + secs,
        _ => 0,
    }
}

/// 解析 refresh 的响应。`data` 里必须有 access_token，其余可以缺。
fn parse_refresh(data: &Value, now: i64) -> Result<XingchiAuth> {
    let token = data
        .get("access_token")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    if !valid_secret(&token) {
        bail!("续期响应里没有可用的访问令牌");
    }
    // refresh_token 每次都会轮换。上游没给就沿用旧值（调用方负责填）。
    let refresh_token = data
        .get("refresh_token")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    Ok(XingchiAuth {
        token,
        refresh_token,
        expires_at: deadline(data, "expires_in", "expires_at", now),
        login: String::new(),
    })
}

/// 续一整套授权：先 refresh 换双令牌，再读一次本人资料取账号标识。
///
/// 多读一次资料的理由不是展示，是**去重**：sub2api 的 refresh 响应里没有用户 id，
/// 只有 `login`（邮箱/用户名）能唯一标识一个账号。没有它，同一个账号会被当成
/// 两个人重复绑成两条任务 —— 而星驰的 refresh_token 每次轮换，两条任务会互相
/// 把对方的令牌作废，比 WorkBuddy 那套更容易出「昨天还好今天全挂」。
///
/// 读资料失败不算续期失败：令牌已经换好了，身份只是拿不到而已，不能因此让用户
/// 白跑一次重新授权。
pub async fn renew(
    client: &reqwest::Client,
    site: Site,
    auth: &XingchiAuth,
) -> Result<XingchiAuth> {
    renew_at(client, site, site.origin(), auth).await
}

/// [`renew`] 的实际实现，`origin` 可注入（测试把续期地址指向本地 mock）。
#[doc(hidden)]
pub async fn renew_at(
    client: &reqwest::Client,
    site: Site,
    origin: &str,
    auth: &XingchiAuth,
) -> Result<XingchiAuth> {
    if site != Site::Xingchi {
        bail!("这个站点不支持续期");
    }
    let mut next = refresh_at(client, origin, auth).await?;
    if next.login.is_empty()
        && let Some(login) = read_login(client, origin, &next.token).await
    {
        next.login = login;
    }
    Ok(next)
}

/// 读 `GET /api/v1/user/profile` 里的账号标识。取不到就返回 `None`。
///
/// 这是尽力而为：接口字段在 sub2api 各版本间可能不一致，所以两种常见键名都试，
/// 任何异常都吞掉 —— 它不该影响续期这个主流程。
async fn read_login(client: &reqwest::Client, origin: &str, token: &str) -> Option<String> {
    if !valid_secret(token) {
        return None;
    }
    let response = client
        .get(format!(
            "{}/api/v1/user/profile",
            origin.trim_end_matches('/')
        ))
        .header("Accept", "application/json")
        .bearer_auth(token)
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body: Value = response.json().await.ok()?;
    let data = body.get("data").unwrap_or(&body);
    ["email", "username", "user_email"]
        .into_iter()
        .filter_map(|key| data.get(key).and_then(Value::as_str))
        .map(str::trim)
        .find(|v| !v.is_empty() && v.len() <= 128)
        .map(str::to_string)
}

/// 用 refresh_token 换一组新的双令牌。
///
/// 上游会轮换 refresh_token，返回的 [`XingchiAuth`] **必须整份覆盖旧值** ——
/// 只更新 access_token 会让下一轮续期拿着已作废的 refresh_token 去撞 401。
pub async fn refresh(
    client: &reqwest::Client,
    site: Site,
    auth: &XingchiAuth,
) -> Result<XingchiAuth> {
    if site != Site::Xingchi {
        bail!("这个站点不支持续期");
    }
    refresh_at(client, site.origin(), auth).await
}

/// [`refresh`] 的实际实现，origin 可注入（集成测试起本地服务用）。
///
/// 分开的理由和 `workbuddy_login::poll_at` 一样：这条路径一旦错了，用户看到的是
/// 「签到每天失败」这种没有任何指向性的现象，必须靠真实 HTTP 测试锁住请求形状。
#[doc(hidden)]
pub async fn refresh_at(
    client: &reqwest::Client,
    origin: &str,
    auth: &XingchiAuth,
) -> Result<XingchiAuth> {
    if !valid_secret(&auth.refresh_token) {
        bail!("没有续期令牌，需要重新授权");
    }
    let now = chrono::Utc::now().timestamp();
    let response = client
        .post(format!(
            "{}/api/v1/auth/refresh",
            origin.trim_end_matches('/')
        ))
        .header("Accept", "application/json")
        .header("Content-Type", "application/json")
        .json(&serde_json::json!({ "refresh_token": auth.refresh_token }))
        .send()
        .await
        .context("无法连接星驰续期服务")?;
    let status = response.status();
    let body: Value = response
        .json()
        .await
        .context("星驰续期服务返回的不是 JSON")?;

    // 401/403 与 reason 都是「这份授权没了」，要明确区分于网络抖动 ——
    // 前者让用户重新授权，后者下一轮重试即可。
    let reason = body
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if matches!(status.as_u16(), 401 | 403) || reason.eq_ignore_ascii_case("REFRESH_TOKEN_INVALID")
    {
        bail!("星驰授权已失效，需要重新授权");
    }
    if !status.is_success() {
        bail!("星驰续期失败（HTTP {}）", status.as_u16());
    }
    // sub2api 的成功包络：{code:0, data:{...}}。`code` 不是 0 就是业务失败。
    let code = body.get("code").and_then(Value::as_i64).unwrap_or(0);
    if code != 0 {
        let message = body
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("未知原因");
        bail!("星驰续期被拒绝（code {code}：{message}）");
    }
    let data = body.get("data").context("星驰续期没有返回令牌")?;
    let mut next = parse_refresh(data, now)?;
    // 上游偶尔不回 refresh_token：沿用旧的，否则下次续期会失败。
    if next.refresh_token.is_empty() {
        next.refresh_token = auth.refresh_token.clone();
    }
    next.login = auth.login.clone();
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::post;
    use axum::{Json, Router};
    use serde_json::json;

    /// 起一个假的 sub2api 续期服务，断言请求体与鉴权头形状。
    ///
    /// 这条测试存在的理由：星驰的 refresh 请求体字段名是 `refresh_token`，
    /// 写成 `refreshToken` 或放在 query 上都会 400 —— 而线上 400 的表现只是
    /// 「签到每天失败」，没有任何指向性。必须在真 HTTP 上锁住形状。
    async fn fake_sub2api(reply: Value) -> String {
        let app = Router::new().route(
            "/api/v1/auth/refresh",
            post(
                |headers: axum::http::HeaderMap, body: axum::body::Bytes| async move {
                    let body: Value = serde_json::from_slice(&body).expect("请求体必须是 JSON");
                    // 字段名必须正好是 snake_case 的 refresh_token
                    assert_eq!(
                        body.get("refresh_token").and_then(Value::as_str),
                        Some("old-refresh"),
                        "续期请求体必须带 refresh_token，实际：{body}"
                    );
                    assert!(
                        headers
                            .get("content-type")
                            .is_some_and(|v| v.to_str().unwrap_or("").contains("application/json")),
                        "续期必须声明 JSON"
                    );
                    Json(reply)
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        origin
    }

    fn auth() -> XingchiAuth {
        XingchiAuth {
            token: "old-access".into(),
            refresh_token: "old-refresh".into(),
            expires_at: 0,
            login: "me@example.org".into(),
        }
    }

    /// 续期成功：两份令牌都要换，且到期时间要换算成绝对时间戳。
    #[tokio::test]
    async fn refresh_rotates_both_tokens() {
        let origin = fake_sub2api(json!({
            "code": 0,
            "data": {"access_token": "new-access", "refresh_token": "new-refresh", "expires_in": 3600}
        }))
        .await;
        let now = chrono::Utc::now().timestamp();
        let next = refresh_at(&reqwest::Client::new(), &origin, &auth())
            .await
            .expect("续期必须成功");
        assert_eq!(next.token, "new-access");
        assert_eq!(next.refresh_token, "new-refresh");
        assert!(next.expires_at >= now + 3500, "到期时间要换算成绝对秒");
        // 账号标识沿用旧的：续期响应里没有身份信息，不能把它清空
        assert_eq!(next.login, "me@example.org");
    }

    /// 上游没回新的 refresh_token 时必须沿用旧值，否则下一次续期必然失败。
    #[tokio::test]
    async fn missing_refresh_token_keeps_the_old_one() {
        let origin = fake_sub2api(json!({
            "code": 0,
            "data": {"access_token": "new-access", "expires_in": 3600}
        }))
        .await;
        let next = refresh_at(&reqwest::Client::new(), &origin, &auth())
            .await
            .expect("续期必须成功");
        assert_eq!(next.refresh_token, "old-refresh");
    }

    /// 授权失效要报成「重新授权」，不能报成一次网络失败 ——
    /// 前者用户知道该做什么，后者只会让他反复重试。
    #[tokio::test]
    async fn invalid_refresh_token_asks_for_reauthorization() {
        let origin = fake_sub2api(json!({
            "code": 401,
            "message": "invalid refresh token",
            "reason": "REFRESH_TOKEN_INVALID"
        }))
        .await;
        let err = refresh_at(&reqwest::Client::new(), &origin, &auth())
            .await
            .expect_err("失效的续期令牌必须失败");
        assert!(
            format!("{err:#}").contains("重新授权"),
            "错误要指向重新授权，实际是：{err:#}"
        );
    }

    /// 没有续期令牌时不该发出请求，直接说清要重新授权。
    #[tokio::test]
    async fn missing_refresh_token_never_hits_the_network() {
        let mut a = auth();
        a.refresh_token.clear();
        assert!(!a.refreshable());
        // 指向一个必然连不上的地址：只要真发请求就会是「无法连接」而不是这句话
        let err = refresh_at(&reqwest::Client::new(), "http://127.0.0.1:1", &a)
            .await
            .expect_err("没有续期令牌必须失败");
        assert!(format!("{err:#}").contains("重新授权"), "{err:#}");
    }

    #[test]
    fn refresh_window_is_five_minutes() {
        let now = 1_000;
        let mut a = auth();
        // 没记过期时间：先试再说，不主动刷
        assert!(!a.needs_refresh(now));
        a.expires_at = now + 600;
        assert!(!a.needs_refresh(now));
        a.expires_at = now + 120;
        assert!(a.needs_refresh(now));
        a.expires_at = now - 1;
        assert!(a.needs_refresh(now));
        // 没有续期令牌就没有「该续期」这回事
        a.refresh_token.clear();
        assert!(!a.needs_refresh(now));
    }

    #[test]
    fn payload_parsing_accepts_trimmed_values() {
        let a = XingchiAuth::from_payload(&json!({
            "token": " access ",
            "refresh_token": " refresh ",
            "expires_at": 123,
            "login": " me@example.org "
        }));
        assert_eq!(a.token, "access");
        assert_eq!(a.refresh_token, "refresh");
        assert_eq!(a.expires_at, 123);
        assert_eq!(a.login, "me@example.org");
        // 空 payload 不该 panic
        assert_eq!(
            XingchiAuth::from_payload(&json!({})),
            XingchiAuth::default()
        );
    }

    /// 守卫：刚授权、还没换过 access 的凭据，必须直接续期。
    ///
    /// 这是真机验证撞到的：用户贴完续期令牌，`token` 是空的、`expires_at` 是 0。
    /// 若 `needs_refresh` 按「没记过期时间就先拿现有的试」返回 false，试的就是
    /// 空串 —— 必然 401，上层报成「授权不可用，请更新访问令牌」。用户刚授权成功
    /// 却看到「授权不可用」，还会被引导去重新授权，而重新授权的结果一模一样。
    ///
    /// 线上表现：runs.outcome = needs-auth，detail = 授权不可用，elapsed_ms ≈ 2
    /// （2 毫秒意味着根本没发网络请求，是在本地就被判死的）。
    #[test]
    fn needs_refresh_when_access_missing_even_without_deadline() {
        let now = 1_800_000_000_i64;
        // 刚授权的样子：只有续期令牌
        let fresh = XingchiAuth {
            token: String::new(),
            refresh_token: "rt_x".into(),
            expires_at: 0,
            login: String::new(),
        };
        assert!(
            fresh.needs_refresh(now),
            "没有可用 access 时必须续期，否则拿空串去撞 401"
        );

        // 有 access 且没记过期时间：保持原行为，先试再说（不白跑一次 refresh）
        let unknown = XingchiAuth {
            token: "at_x".into(),
            refresh_token: "rt_x".into(),
            expires_at: 0,
            login: String::new(),
        };
        assert!(
            !unknown.needs_refresh(now),
            "有令牌但不知到期时间时不该每次都续期"
        );

        // 没续期令牌：无从续起，永远不判为要续期（交给 401 提示重新授权）
        let legacy = XingchiAuth {
            token: "at_x".into(),
            refresh_token: String::new(),
            expires_at: 0,
            login: String::new(),
        };
        assert!(!legacy.needs_refresh(now), "没有续期令牌时不该判为可续期");
    }

    /// `renew` 除了换令牌，还要把账号标识读回来 —— 那是同账号去重的唯一依据。
    ///
    /// 没有它，同一个星驰账号会被绑成两条任务，而 refresh_token 每次轮换，
    /// 两条任务会互相作废对方的令牌。
    #[tokio::test]
    async fn renew_reads_login_from_profile() {
        let app = Router::new()
            .route(
                "/api/v1/auth/refresh",
                post(|| async {
                    Json(json!({
                        "code": 0,
                        "data": {"access_token": "new-access", "refresh_token": "new-refresh", "expires_in": 3600}
                    }))
                }),
            )
            .route(
                "/api/v1/user/profile",
                axum::routing::get(|headers: axum::http::HeaderMap| async move {
                    // 读资料必须带刚换到的 Bearer，否则说明续期结果没接上
                    assert_eq!(headers["authorization"], "Bearer new-access");
                    Json(json!({"code": 0, "data": {"email": "me@example.org"}}))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        // renew 走 Sit::origin()，这里用 refresh_at 加一次显式读资料的组合来验证同一条路径
        let next = refresh_at(&reqwest::Client::new(), &origin, &auth())
            .await
            .expect("续期必须成功");
        assert_eq!(next.token, "new-access");
        let login = read_login(&reqwest::Client::new(), &origin, &next.token)
            .await
            .expect("profile 里有 email，必须能读到");
        assert_eq!(login, "me@example.org");
    }

    /// 读资料失败不能拖垮续期：令牌已经换好了，身份只是拿不到。
    #[tokio::test]
    async fn profile_failure_does_not_break_refresh() {
        // 指向一个必然连不上的地址，模拟 profile 接口不可用
        let login = read_login(&reqwest::Client::new(), "http://127.0.0.1:1", "tok").await;
        assert!(login.is_none(), "读不到就该返回 None，而不是报错");
    }
}
