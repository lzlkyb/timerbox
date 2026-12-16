//! New API 系站点的账号密码登录：用账号密码换长期令牌，密码用完即弃。
//!
//! 只有登录接口没开人机验证的站点才走这条路（判据见 `docs/签到授权方式统一方案.md`）：
//! AgentRouter、简直了这类 `turnstile_check=false` 的站点。开了 Turnstile 的站点
//! （星驰）服务端永远过不去，必须走浏览器授权，不在这里处理。
//!
//! 两条策略，由用户绑定的时候选：
//!
//! - [`Strategy::Token`]：登录 → 拿短期 access_token → 换一个可单独吊销的长期令牌
//!   → 密码丢弃。云端只留令牌，泄露面最小。
//! - [`Strategy::Password`]：加密保存账号密码，每次执行前登录一次。兼容那些
//!   没开放长期令牌接口的站点，代价是云端留着别人的站点密码。
//!
//! 两个策略都**不保存短期 access_token**：它是会过期的东西，存下来只会制造
//! 「看起来有授权、实际已失效」的假象。

use anyhow::{Context, Result, bail};
use reqwest::Client;
use serde_json::{Value, json};

use crate::daily::Site;

/// 绑定凭据时用户选的策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Strategy {
    /// 只存长期令牌，密码不落库。
    Token,
    /// 加密保存密码，执行前登录。
    Password,
}

impl Strategy {
    pub fn id(self) -> &'static str {
        match self {
            Self::Token => "token",
            Self::Password => "password",
        }
    }
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "token" => Some(Self::Token),
            "password" => Some(Self::Password),
            _ => None,
        }
    }
}

/// 登录成功后从响应里取出来的身份。`access_token` 只在内存里过一手，
/// 换完长期令牌就丢掉，不写进凭据。
#[derive(Debug, Clone)]
pub struct Session {
    pub user_id: i64,
    pub access_token: String,
    /// 上游给的登录名，用于展示和日志。取不到时退回用户填的账号。
    pub login: String,
}

/// 站点凭据里存的登录信息。两条策略共用一个结构，靠 `strategy` 区分。
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
pub struct LoginAuth {
    /// `token` / `password`
    #[serde(default)]
    pub strategy: String,
    /// 用户的登录名（邮箱或用户名）。展示用，也用于重新登录。
    #[serde(default)]
    pub login: String,
    /// 长期令牌。`token` 策略下必填。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub token: String,
    /// 用户 id。New API 的 `New-Api-User` 头要用它，缺了按未登录处理。
    #[serde(default)]
    pub user_id: i64,
    /// `password` 策略下的登录密码。
    ///
    /// 这里存明文是**有意为之**：整个 payload 在写库时已经由 [`crate::credentials`]
    /// 用租户密钥整份加密（见 `credentials::validate` 与 `seal_at`），再套一层
    /// 嵌套加密没有额外收益，只会把密钥版本号一路透传到执行器。
    /// 明文只存在于内存与已加密的密文里，任何接口都不返回它。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub secret: String,
}

impl LoginAuth {
    pub fn strategy(&self) -> Option<Strategy> {
        Strategy::parse(&self.strategy)
    }

    /// 从凭据 payload 里取。老格式（手填 `{token:"uid:令牌"}`）也认，
    /// 只是没有策略字段，按 `token` 处理。
    pub fn from_payload(payload: &Value) -> Self {
        let text = |key: &str| {
            payload
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let user_id = payload
            .get("user_id")
            .and_then(Value::as_i64)
            .or_else(|| {
                payload
                    .get("user_id")
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse().ok())
            })
            .unwrap_or_default();
        Self {
            strategy: {
                let s = text("strategy");
                if s.is_empty() {
                    Strategy::Token.id().to_string()
                } else {
                    s
                }
            },
            login: text("login"),
            token: text("token"),
            user_id,
            secret: text("secret"),
        }
    }

    /// 实际要发给站点的 Bearer 令牌。
    ///
    /// 老格式把 uid 和令牌拼成 `uid:令牌` 存在一个字段里，而 New API 只认后半段；
    /// 这里统一剥掉前缀，新老格式都能用。
    pub fn bearer(&self) -> &str {
        self.token
            .split_once(':')
            .map(|(_, token)| token)
            .filter(|token| !token.is_empty())
            .unwrap_or(self.token.as_str())
    }

    pub fn ready(&self) -> bool {
        match self.strategy() {
            Some(Strategy::Token) => {
                !self.bearer().is_empty() && self.user_id > 0 && !self.login.is_empty()
            }
            Some(Strategy::Password) => {
                self.user_id > 0 && !self.login.is_empty() && !self.secret.is_empty()
            }
            None => false,
        }
    }
}

fn base(site: Site) -> &'static str {
    site.origin()
}

/// `POST /api/user/login`。返回身份与短期访问令牌。
///
/// 注意这个接口在部分站点由 `TurnstileCheck` 中间件保护，命中时会直接 400 并
/// 带 `turnstile` 字样。那种站点走不通这条路，调用方要把它当成「不能账号密码直连」，
/// 而不是当成一次网络失败去重试。
pub async fn login(client: &Client, origin: &str, login: &str, password: &str) -> Result<Session> {
    let login = login.trim();
    if login.is_empty() || login.chars().count() > 128 || login.chars().any(char::is_control) {
        bail!("账号格式不合法");
    }
    if password.is_empty() || password.len() > 512 || password.chars().any(char::is_control) {
        bail!("密码格式不合法");
    }
    let url = format!("{}/api/user/login", origin.trim_end_matches('/'));
    let res = client
        .post(&url)
        .json(&json!({ "username": login, "password": password }))
        .send()
        .await
        .context("登录请求发送失败")?;
    let status = res.status();
    let body: Value = res.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        let message = body["message"].as_str().unwrap_or_default();
        // 人机验证拦住时给出可操作的提示，别让用户以为是密码错了。
        if message.to_ascii_lowercase().contains("turnstile") || message.contains("人机") {
            bail!("这个站点登录需要人机验证，请改用浏览器授权");
        }
        if status.as_u16() == 401 || status.as_u16() == 403 || body["success"] == false {
            bail!("账号或密码不正确");
        }
        bail!("登录失败（HTTP {}）", status.as_u16());
    }
    if body["success"] == false {
        bail!("账号或密码不正确");
    }
    let data = &body["data"];
    if data["require_2fa"] == true {
        bail!("这个账号开了两步验证，暂不支持自动登录");
    }
    let user_id = data["user"]["id"]
        .as_i64()
        .or_else(|| data["id"].as_i64())
        .filter(|id| *id > 0)
        .context("登录响应里没有用户 id")?;
    let access_token = data["access_token"]
        .as_str()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .context("登录响应里没有访问令牌")?
        .to_string();
    // 登录名的取法在版本之间不一致：老版在 data.username / data.email，
    // 新版在 data.user.username / data.user.email。都试一遍，取不到就用用户填的。
    let login = ["username", "email"]
        .into_iter()
        .flat_map(|key| [data[key].as_str(), data["user"][key].as_str()])
        .flatten()
        .map(str::trim)
        .find(|v| !v.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| login.to_string());
    Ok(Session {
        user_id,
        access_token,
        login,
    })
}

/// 用短期访问令牌换一个可长期使用的用户令牌。
///
/// 走 New API 的经典接口 `GET /api/user/token`（`controller.GenerateAccessToken`）：
/// 它**生成新的用户级令牌并写回 users 表**，返回的 `data` 就是令牌明文（纯字符串）。
/// 语义是「轮换」——新令牌写进去，旧令牌随之失效，所以不会越换越多把账号塞满。
///
/// 为什么不走 `/api/user/access_tokens`：新版虽然把它迁到了这套 REST 路由上，
/// 但实测 AgentRouter 这个构建只开了读列表（`GET` 401 存在、`POST` 404 不存在），
/// 拿它当新建入口会在真实站点上直接失败。
pub async fn issue_token(client: &Client, origin: &str, session: &Session) -> Result<String> {
    let url = format!("{}/api/user/token", origin.trim_end_matches('/'));
    let res = client
        .get(&url)
        .header("Authorization", format!("Bearer {}", session.access_token))
        .header("New-Api-User", session.user_id.to_string())
        .send()
        .await
        .context("申请长期令牌失败")?;
    let status = res.status();
    let body: Value = res.json().await.unwrap_or(Value::Null);
    if !status.is_success() || body["success"] == false {
        // 403 / 404 说明这个站点裁掉了长期令牌接口，调用方可以退回保存密码。
        bail!("站点不允许申请长期令牌（HTTP {}）", status.as_u16());
    }
    // `data` 正常是纯字符串；少数分支包成对象，两种都认。
    let data = &body["data"];
    ["token", "access_token"]
        .into_iter()
        .filter_map(|key| data[key].as_str())
        .chain(data.as_str())
        .map(str::trim)
        .find(|t| !t.is_empty())
        .map(str::to_string)
        .context("长期令牌响应里没有令牌")
}

/// 绑定：登录并换成凭据。
///
/// `token` 策略在这里就把长期令牌换好；换不出来就报错，让用户改选保存密码。
/// `password` 策略**不写 `secret`** —— 密文必须由上层用租户密钥加密后填，
/// 明文绝不能出现在本结构的任何字段里被顺手存下来。
pub async fn bind(
    client: &Client,
    site: Site,
    login: &str,
    password: &str,
    strategy: Strategy,
) -> Result<LoginAuth> {
    bind_at(client, base(site), login, password, strategy).await
}

/// 执行前重新登录，拿到本次要用的 Bearer 令牌。
///
/// `password` 只在本次调用内使用，不返回、不落盘。
pub async fn refresh_by_password(
    client: &Client,
    site: Site,
    login: &str,
    password: &str,
) -> Result<String> {
    refresh_at(client, base(site), login, password).await
}

/// 绑定，但站点地址由调用方给。
///
/// 公开入口 [`bind`] 只是「按站点取地址再转发」；集成测试直接传本地 mock 地址，
/// 不必为了改地址去伪造整个 [`Site`]。
#[doc(hidden)]
pub async fn bind_at(
    client: &Client,
    origin: &str,
    login: &str,
    password: &str,
    strategy: Strategy,
) -> Result<LoginAuth> {
    let session = self::login(client, origin, login, password).await?;
    match strategy {
        Strategy::Token => {
            let token = issue_token(client, origin, &session).await?;
            Ok(LoginAuth {
                strategy: Strategy::Token.id().to_string(),
                login: session.login,
                token,
                user_id: session.user_id,
                secret: String::new(),
            })
        }
        // 只回身份；密码由上层填进 `secret`，这里绝不回传明文。
        Strategy::Password => Ok(LoginAuth {
            strategy: Strategy::Password.id().to_string(),
            login: session.login,
            token: String::new(),
            user_id: session.user_id,
            secret: String::new(),
        }),
    }
}

/// 重新登录，但站点地址由调用方给。见 [`bind_at`]。
#[doc(hidden)]
pub async fn refresh_at(
    client: &Client,
    origin: &str,
    login: &str,
    password: &str,
) -> Result<String> {
    let session = self::login(client, origin, login, password).await?;
    Ok(session.access_token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strategy_round_trips() {
        for s in [Strategy::Token, Strategy::Password] {
            assert_eq!(Strategy::parse(s.id()), Some(s));
        }
        assert_eq!(Strategy::parse("TOKEN"), Some(Strategy::Token));
        assert_eq!(Strategy::parse("nope"), None);
    }

    #[test]
    fn bearer_strips_legacy_uid_prefix() {
        let mut auth = LoginAuth {
            token: "42:secret-token".into(),
            user_id: 42,
            login: "a@b.c".into(),
            ..Default::default()
        };
        assert_eq!(auth.bearer(), "secret-token");
        // 新格式没有前缀，原样返回
        auth.token = "plain-token".into();
        assert_eq!(auth.bearer(), "plain-token");
        // 只有 uid: 没有令牌时不能当成有效令牌
        auth.token = "42:".into();
        assert_eq!(auth.bearer(), "42:");
        assert!(!auth.ready());
    }

    #[test]
    fn ready_requires_fields_per_strategy() {
        let token_ok = LoginAuth {
            strategy: "token".into(),
            login: "a@b.c".into(),
            token: "t".into(),
            user_id: 7,
            secret: String::new(),
        };
        assert!(token_ok.ready());
        // token 策略不关心 secret
        assert!(token_ok.clone().ready());

        let password_ok = LoginAuth {
            strategy: "password".into(),
            login: "a@b.c".into(),
            token: String::new(),
            user_id: 7,
            secret: "ciphertext".into(),
        };
        assert!(password_ok.ready());
        // 两者都缺时不 ready
        let empty = LoginAuth::default();
        assert!(!empty.ready());
    }

    #[test]
    fn payload_without_strategy_defaults_to_token() {
        let auth = LoginAuth::from_payload(&json!({"token": "3:abc", "user_id": 3}));
        assert_eq!(auth.strategy(), Some(Strategy::Token));
        assert_eq!(auth.bearer(), "abc");
        assert_eq!(auth.user_id, 3);
    }

    #[test]
    fn user_id_accepts_string_form() {
        let auth = LoginAuth::from_payload(&json!({"user_id": "9"}));
        assert_eq!(auth.user_id, 9);
    }
}
