//! MiniMax Code（agent.minimax.cn）的设备授权、续期与签到请求签名，两端共用。
//!
//! MiniMax Code 走官方 OAuth 2.0 设备授权（RFC 8628），不读取桌面端本地凭据，
//! 也不解密任何客户端存储：
//!
//! ```text
//! POST {account}/oauth2/device/code   （client_id=mcode-public，S256 PKCE）
//!   → {device_code, user_code, verification_uri_complete, interval, expires_in}
//! 用户在浏览器打开 verification_uri_complete 并确认 user_code
//! POST {account}/oauth2/token         （grant_type=device_code + code_verifier）
//!   → {access_token, refresh_token, expires_in}
//! POST {account}/oauth2/token         （grant_type=refresh_token，refresh 轮换）
//! ```
//!
//! 签到接口在 `agent.minimax.cn`，每个请求带 `x-timestamp` / `x-signature` / `yy`
//! 三个签名头（桌面端公开协议，盐与常量是客户端公开值，不是用户凭据）：
//!
//! ```text
//! x-signature = md5(秒级时间戳 + 盐 + body)
//! yy          = md5(quote(路径?query) + "_" + body + md5(毫秒时间戳) + "ooui")
//! ```
//!
//! - 两条签到请求都必须带 `timezone_id=<IANA>`（固定 `Asia/Shanghai`，按北京时间算
//!   「今天」）。只带 `timezone_offset` 或省略会被上游回 `invalid timezone_id`。
//! - `GET  /minimax-cloud/api/v1/signin/status`：`data.days[]` 里 `is_today` 那项，
//!   `status=2` 可领取、`3` 已领取、`4` 不可用；`1` 是未来天数（旧版协议当未领取，兼容放行）。
//! - `POST /minimax-cloud/api/v1/signin/claim`（body `{}`）：`claim_result=1` 本次成功、
//!   `2` 今日已领过（幂等）。
//! - 登录态失效：HTTP 401/403 或 `base_resp.status_code == 1022100011`。
//!
//! 注意：refresh_token 是轮换制，同一份凭据只能在一处刷新（换出去旧的立即作废）。
//! 所以同一账号不要同时在本机与云端执行，本机客户端在线时也不要再开一份授权。

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::daily::Site;

/// 提前多久续期，与 WorkBuddy / 星驰一致。
const REFRESH_MARGIN_SECS: i64 = 300;
/// 签到接口（也是凭据 origin）的归属域。
pub const API_ORIGIN: &str = "https://agent.minimax.cn";
/// 签到按北京时间算「今天」。上游只认 IANA 时区名：只带 `timezone_offset` 或省略
/// 会回 `invalid timezone_id`，状态查询因此拿不到 `days`，初始化会被误判成失败。
pub const TIMEZONE_ID: &str = "Asia/Shanghai";
/// OAuth 设备授权与续期的归属域。
pub const ACCOUNT_ORIGIN: &str = "https://account.minimax.cn";
const DEVICE_ENDPOINT: &str = "/oauth2/device/code";
const TOKEN_ENDPOINT: &str = "/oauth2/token";
const SIGNIN_STATUS_PATH: &str = "/minimax-cloud/api/v1/signin/status";
const SIGNIN_CLAIM_PATH: &str = "/minimax-cloud/api/v1/signin/claim";
const CLIENT_ID: &str = "mcode-public";
const SCOPE: &str = "agent.default";
const AUDIENCE: &str = "agent-backend";
const DEVICE_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// 桌面端版本号：参与请求签名，客户端升级时这里同步。
pub const DESKTOP_VERSION: &str = "3.1.6";
/// 客户端公开的签名盐（不是用户凭据；服务端若轮换需同步发版更新）。
const SIGN_SALT: &str = "I*7Cf%WZ#S&%1RlZJ&C2";
/// 登录态失效的业务码。
pub const SESSION_INVALID_CODE: i64 = 1022100011;
/// 明确表示 refresh token 已失效的 OAuth 错误码。
const REFRESH_DEAD_CODES: &[&str] = &["invalid_grant", "invalid_token", "unauthorized_client"];

fn is_zero(v: &i64) -> bool {
    *v == 0
}

/// 非空、长度合理、不含空白与控制字符。
fn valid_secret(s: &str) -> bool {
    !s.is_empty() && s.len() <= 65536 && s.bytes().all(|b| b.is_ascii_graphic())
}

/// MiniMax 凭据。access_token 短期有效，refresh_token 轮换续期。
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct MinimaxAuth {
    #[serde(default)]
    pub token: String,
    #[serde(default)]
    pub refresh_token: String,
    /// access_token 到期时间（Unix 秒）。0 表示未知，按「先试再说」处理。
    #[serde(default, skip_serializing_if = "is_zero")]
    pub expires_at: i64,
    /// 展示用的账号标识（拿不到就空）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub login: String,
}

impl MinimaxAuth {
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

    pub fn refreshable(&self) -> bool {
        valid_secret(&self.refresh_token)
    }

    /// 没有可用 access，或快到期了。没记过期时间时先拿现有的试，401 再续。
    pub fn needs_refresh(&self, now: i64) -> bool {
        if !self.refreshable() {
            return false;
        }
        if self.token.is_empty() {
            return true;
        }
        self.expires_at > 0 && self.expires_at - now < REFRESH_MARGIN_SECS
    }

    pub fn expires_in(&self, now: i64) -> Option<i64> {
        (self.expires_at > 0).then(|| self.expires_at - now)
    }
}

// ---- 设备授权（RFC 8628）--------------------------------------------------

/// 设备码申请结果。`verifier` 是 PKCE 的 code_verifier，轮询换令牌时要回传。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceStart {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub interval_secs: u64,
    pub expires_in_secs: u64,
    pub verifier: String,
}

/// 轮询一次的结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DevicePoll {
    Pending,
    /// 上游要求放慢轮询（`slow_down`）。
    SlowDown,
    Done(MinimaxAuth),
    /// 授权被拒 / 过期 / 用户取消，需要重新发起。
    Denied(String),
}

/// 申请一组设备码（带 S256 PKCE）。
pub async fn start_device(client: &reqwest::Client, origin: &str) -> Result<DeviceStart> {
    let verifier = pkce_verifier();
    let challenge = pkce_challenge(&verifier);
    let body = form_encode(&[
        ("client_id", CLIENT_ID),
        ("scope", SCOPE),
        ("audience", AUDIENCE),
        ("code_challenge", &challenge),
        ("code_challenge_method", "S256"),
    ]);
    let response = client
        .post(format!("{}{DEVICE_ENDPOINT}", origin.trim_end_matches('/')))
        .header("Accept", "application/json")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .context("无法连接 MiniMax 授权服务")?;
    let status = response.status();
    let text = response.text().await.context("MiniMax 授权服务没有响应")?;
    let body: Value = serde_json::from_str(&text).context("MiniMax 授权服务返回的不是 JSON")?;
    if !status.is_success() {
        let err = body["error"].as_str().unwrap_or("unknown");
        let desc = body["error_description"].as_str().unwrap_or("");
        bail!(
            "MiniMax 设备授权申请失败（HTTP {} {} {}）",
            status.as_u16(),
            err,
            desc
        );
    }
    let pick = |key: &str| {
        body[key]
            .as_str()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    };
    let device_code = pick("device_code").context("设备授权响应缺少 device_code")?;
    let user_code = pick("user_code").context("设备授权响应缺少 user_code")?;
    let verification_uri = pick("verification_uri_complete")
        .or_else(|| pick("verification_uri"))
        .context("设备授权响应缺少 verification_uri")?;
    // 校验地址落在 miniMax 官方授权域，别把一个任意 URL 交给系统浏览器。
    let url = url::Url::parse(&verification_uri).context("设备授权地址不合法")?;
    let allowed = url::Url::parse(origin)
        .ok()
        .map(|u| u.origin().ascii_serialization());
    if !url.scheme().eq("https")
        || !url.username().is_empty()
        || url.password().is_some()
        || Some(url.origin().ascii_serialization()) != allowed
    {
        bail!("MiniMax 设备授权地址不在允许范围内");
    }
    Ok(DeviceStart {
        device_code,
        user_code,
        verification_uri,
        interval_secs: body["interval"].as_u64().unwrap_or(3).max(1),
        expires_in_secs: body["expires_in"].as_u64().unwrap_or(300).max(1),
        verifier,
    })
}

/// 用设备码轮询令牌。`authorization_pending` 返回 `Pending`，成功后返回整份凭据。
pub async fn poll_device(
    client: &reqwest::Client,
    origin: &str,
    device_code: &str,
    verifier: &str,
    now: i64,
) -> Result<DevicePoll> {
    let body = form_encode(&[
        ("grant_type", DEVICE_GRANT_TYPE),
        ("device_code", device_code),
        ("client_id", CLIENT_ID),
        ("code_verifier", verifier),
    ]);
    let response = client
        .post(format!("{}{TOKEN_ENDPOINT}", origin.trim_end_matches('/')))
        .header("Accept", "application/json")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .context("无法连接 MiniMax 授权服务")?;
    let status = response.status();
    let text = response.text().await.context("MiniMax 授权服务没有响应")?;
    let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if !status.is_success() {
        let err = body["error"].as_str().unwrap_or_default();
        return Ok(match err {
            "authorization_pending" => DevicePoll::Pending,
            "slow_down" => DevicePoll::SlowDown,
            "invalid_grant"
            | "invalid_token"
            | "expired_token"
            | "access_denied"
            | "unauthorized_client" => {
                DevicePoll::Denied(format!("MiniMax 授权未完成或已过期（{err}），请重新登录"))
            }
            _ => DevicePoll::Denied(format!("MiniMax 授权失败（HTTP {}）", status.as_u16())),
        });
    }
    let Some(mut auth) = parse_token(&body, now) else {
        return Ok(DevicePoll::Denied(
            "MiniMax 授权响应缺少令牌，请重新登录".into(),
        ));
    };
    if auth.login.is_empty() {
        auth.login = login_of(&body);
    }
    Ok(DevicePoll::Done(auth))
}

/// 解析 OAuth token 响应里的双令牌。
fn parse_token(body: &Value, now: i64) -> Option<MinimaxAuth> {
    let access = body["access_token"]
        .as_str()
        .map(str::trim)
        .unwrap_or_default();
    let refresh = body["refresh_token"]
        .as_str()
        .map(str::trim)
        .unwrap_or_default();
    if !valid_secret(access) || !valid_secret(refresh) {
        return None;
    }
    let expires_in = body["expires_in"].as_i64().unwrap_or(3600);
    Some(MinimaxAuth {
        token: access.to_string(),
        refresh_token: refresh.to_string(),
        expires_at: if expires_in > 0 { now + expires_in } else { 0 },
        login: String::new(),
    })
}

/// 尽力从响应里取账号标识（字段随版本可能不同）。
fn login_of(body: &Value) -> String {
    for user in [&body["user"], &body["account"], body] {
        for key in ["email", "username", "nickname", "name"] {
            if let Some(v) = user.get(key).and_then(Value::as_str) {
                let v = v.trim();
                if !v.is_empty() && v.chars().count() <= 128 {
                    return v.to_string();
                }
            }
        }
    }
    String::new()
}

/// 用 refresh_token 换一组新的双令牌。refresh 会轮换，返回整份覆盖旧值。
pub async fn refresh_at(
    client: &reqwest::Client,
    origin: &str,
    auth: &MinimaxAuth,
) -> Result<MinimaxAuth> {
    if !valid_secret(&auth.refresh_token) {
        bail!("没有续期令牌，需要重新授权");
    }
    let now = chrono::Utc::now().timestamp();
    let body = form_encode(&[
        ("grant_type", "refresh_token"),
        ("refresh_token", &auth.refresh_token),
        ("client_id", CLIENT_ID),
        ("scope", SCOPE),
        ("audience", AUDIENCE),
    ]);
    let response = client
        .post(format!("{}{TOKEN_ENDPOINT}", origin.trim_end_matches('/')))
        .header("Accept", "application/json")
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .context("无法连接 MiniMax 授权服务")?;
    let status = response.status();
    let text = response.text().await.context("MiniMax 授权服务没有响应")?;
    let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let err = body["error"].as_str().unwrap_or_default();
    if REFRESH_DEAD_CODES.contains(&err) {
        bail!("MiniMax 授权已失效，需要重新授权");
    }
    if !status.is_success() {
        bail!("MiniMax 续期失败（HTTP {}）", status.as_u16());
    }
    let mut next = parse_token(&body, now).context("MiniMax 续期响应里没有可用令牌")?;
    next.login = auth.login.clone();
    Ok(next)
}

/// 续期并保留展示用账号标识。`origin` 是账号域（测试注入本地地址）。
pub async fn renew_at(
    client: &reqwest::Client,
    origin: &str,
    auth: &MinimaxAuth,
) -> Result<MinimaxAuth> {
    let mut next = refresh_at(client, origin, auth).await?;
    if next.login.is_empty() {
        next.login = auth.login.clone();
    }
    Ok(next)
}

/// 续期（生产入口，固定连官方账号域）。
pub async fn renew(
    client: &reqwest::Client,
    site: Site,
    auth: &MinimaxAuth,
) -> Result<MinimaxAuth> {
    if site != Site::Minimax {
        bail!("这个站点不支持续期");
    }
    renew_at(client, ACCOUNT_ORIGIN, auth).await
}

// ---- 签到请求签名 ---------------------------------------------------------

/// 百分号编码：保留 RFC 3986 unreserved 与 `/`（与 Python `quote(s, safe='/')` 一致）。
fn quote_path(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    for b in s.bytes() {
        let keep = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/');
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn md5_hex(text: &str) -> String {
    use md5::{Digest, Md5};
    let digest = Md5::digest(text.as_bytes());
    let mut out = String::with_capacity(32);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn form_encode(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", quote_path(k), quote_path(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// 生成一次签名请求的 query 串与请求头（返回给调用方拼到 reqwest 请求上）。
///
/// `now_ms` 由调用方传入，测试用它钉住向量；body 为 GET 时的空串或 POST 的 JSON 文本。
pub fn sign(
    path: &str,
    token: &str,
    body: &str,
    now_ms: i64,
) -> (String, Vec<(&'static str, String)>) {
    let sec = now_ms.div_euclid(1000);
    let ms = now_ms.to_string();
    // 顺序与桌面端一致：服务端按收到的请求重算签名，重复的 unix 参数也不能省。
    let query = form_encode(&[
        ("device_platform", "web"),
        ("biz_id", "3"),
        ("app_id", "3001"),
        ("version_code", "22201"),
        ("unix", &ms),
        ("timezone_offset", "28800"),
        ("timezone_id", TIMEZONE_ID),
        ("is_desktop", "1"),
        ("desktop_version", DESKTOP_VERSION),
        ("sys_language", "zh"),
        ("lang", "zh"),
        ("uuid", "null"),
        ("device_id", "48372915"),
        ("os_name", "macOS"),
        ("browser_name", "Chrome"),
        ("browser_language", "zh-CN"),
        ("browser_platform", "MacIntel"),
        ("user_id", "0"),
        ("op_ticket", "undefined"),
        ("screen_width", "1512"),
        ("screen_height", "982"),
        ("client", "desktop"),
        ("unix", &ms),
        ("token", token),
    ]);
    let full = format!("{path}?{query}");
    let yy = md5_hex(&format!(
        "{}_{}{}ooui",
        quote_path(&full),
        body,
        md5_hex(&ms)
    ));
    let x_signature = md5_hex(&format!("{sec}{SIGN_SALT}{body}"));
    let user_agent = format!(
        "MiniMaxAgent Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) MiniMax/{DESKTOP_VERSION} Chrome/148.0.0.0 Safari/537.36"
    );
    (
        query,
        vec![
            ("x-timestamp", sec.to_string()),
            ("x-signature", x_signature),
            ("yy", yy),
            ("authorization", format!("Bearer {token}")),
            ("user-agent", user_agent),
        ],
    )
}

pub fn signin_status_path() -> &'static str {
    SIGNIN_STATUS_PATH
}

pub fn signin_claim_path() -> &'static str {
    SIGNIN_CLAIM_PATH
}

/// 当前毫秒时间戳，签名用。
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 随机生成 PKCE code_verifier（32 字节 base64url 无填充）。
fn pkce_verifier() -> String {
    use base64::Engine;
    let mut bytes = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// S256 code_challenge。
fn pkce_challenge(verifier: &str) -> String {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(verifier.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest)
}

// 供测试与调用方构造 device flow 的请求体。
#[doc(hidden)]
pub fn form_body(pairs: &[(&str, &str)]) -> String {
    form_encode(pairs)
}

#[doc(hidden)]
pub fn json_empty() -> Value {
    json!({})
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 签名向量（Python 参考实现按同一常量算出），锁住 query 顺序与两个 md5 公式。
    #[test]
    fn signature_matches_reference_vectors() {
        let ms = 1_766_123_456_789i64;
        let (query, headers) = sign(SIGNIN_STATUS_PATH, "tok_abc", "", ms);
        assert_eq!(
            query,
            "device_platform=web&biz_id=3&app_id=3001&version_code=22201&unix=1766123456789&timezone_offset=28800&timezone_id=Asia/Shanghai&is_desktop=1&desktop_version=3.1.6&sys_language=zh&lang=zh&uuid=null&device_id=48372915&os_name=macOS&browser_name=Chrome&browser_language=zh-CN&browser_platform=MacIntel&user_id=0&op_ticket=undefined&screen_width=1512&screen_height=982&client=desktop&unix=1766123456789&token=tok_abc"
        );
        let head = |name: &str| {
            headers
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        assert_eq!(head("yy"), "021641e4c2216a5c912a31fe6c97c854");
        assert_eq!(head("x-signature"), "f524de5759fe892633c2f1f9c17e9874");
        assert_eq!(head("x-timestamp"), "1766123456");
        assert_eq!(head("authorization"), "Bearer tok_abc");

        let (_, claim_headers) = sign(SIGNIN_CLAIM_PATH, "tok_abc", "{}", ms);
        let claim = |name: &str| {
            claim_headers
                .iter()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        assert_eq!(claim("yy"), "122929cb530fbde7bd5beb4f81c10934");
        assert_eq!(claim("x-signature"), "6ff9f7ec443a7be81628355ae7605582");
    }

    #[test]
    fn auth_refresh_rules() {
        // 没记过期时间、有 access：先用现有的试，不白跑 refresh
        let auth = MinimaxAuth {
            token: "mmoat_a".into(),
            refresh_token: "mmort_r".into(),
            expires_at: 0,
            login: "u@example.org".into(),
        };
        assert!(auth.refreshable());
        assert!(!auth.needs_refresh(1_000));
        // 没有 access 但有 refresh：必须先续期（刚绑定时就是这个状态）
        let bare = MinimaxAuth {
            refresh_token: "mmort_r".into(),
            ..Default::default()
        };
        assert!(bare.needs_refresh(1_000));
        // 快到期：提前 5 分钟续
        let expiring = MinimaxAuth {
            expires_at: 1_200,
            ..auth.clone()
        };
        assert!(expiring.needs_refresh(1_000));
        assert_eq!(expiring.expires_in(1_000), Some(200));
        // 没有 refresh：不可续期
        let none = MinimaxAuth {
            token: "mmoat_a".into(),
            ..Default::default()
        };
        assert!(!none.refreshable());
        assert!(!none.needs_refresh(1_000));
    }

    #[test]
    fn token_parse_accepts_real_shape_and_rejects_broken() {
        let ok = json!({
            "access_token": "mmoat_abc", "refresh_token": "mmort_def",
            "token_type": "Bearer", "expires_in": 3600, "scope": "agent.default"
        });
        let auth = parse_token(&ok, 1_000).expect("应解析成功");
        assert_eq!(auth.token, "mmoat_abc");
        assert_eq!(auth.refresh_token, "mmort_def");
        assert_eq!(auth.expires_at, 4_600);
        // 缺任何一个令牌都不算成功
        assert!(parse_token(&json!({"access_token": "mmoat_abc"}), 1_000).is_none());
        assert!(parse_token(&json!({"refresh_token": "mmort_def"}), 1_000).is_none());
        assert!(parse_token(&json!({"error": "invalid_grant"}), 1_000).is_none());
        // 登录态失效错误码是常量，别漂移
        assert_eq!(SESSION_INVALID_CODE, 1022100011);
    }

    #[test]
    fn form_encoding_keeps_reserved_chars_safe() {
        assert_eq!(quote_path("a b/c?d=e&f"), "a%20b/c%3Fd%3De%26f");
        assert_eq!(
            form_encode(&[("grant_type", DEVICE_GRANT_TYPE)]),
            "grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code"
        );
    }
}
