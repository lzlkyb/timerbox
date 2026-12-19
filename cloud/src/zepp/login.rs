use super::*;

/// 普通登录失败（网络抖动、5xx 等）后的重试间隔：保持原有 30 分钟。
const LOGIN_RETRY_SECS: i64 = 1800;

/// 429 的最小等待：至少 1 小时。上游按出口 IP 累计登录次数限流，30 分钟一轮
/// 只会在限流窗口里继续撞，拖长恢复时间。
const RATE_LIMIT_MIN_SECS: i64 = 3600;

/// 与执行器 `apply` 的退避上限一致：最多等 3 小时。
const RETRY_CAP_SECS: i64 = 3 * 3600;

/// 登录接口被限流（HTTP 429）。携带上游要求的等待秒数（`Retry-After` 只认秒数写法）。
///
/// 单独成一个错误类型是为了让上层把它和普通网络错误区分开：429 要拉长退避并触发
/// 该出口的冷却，文案仍与 `登录异常: HTTP 429 Too Many Requests` 保持一致。
#[derive(Debug)]
pub(super) struct RateLimited {
    pub(super) retry_after: Option<i64>,
}

impl std::fmt::Display for RateLimited {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "登录异常: HTTP 429 Too Many Requests")
    }
}

impl std::error::Error for RateLimited {}

/// `Retry-After` 只认正整数秒；HTTP 日期写法或缺省当作没给。
fn parse_retry_after(value: Option<&str>) -> Option<i64> {
    value
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|v| *v > 0)
}

fn retry_after_secs(resp: &reqwest::Response) -> Option<i64> {
    parse_retry_after(
        resp.headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok()),
    )
}

/// [`acquire_tokens`] 的结果：要么拿到一套令牌，要么已经有了给用户的结论
/// （需要重新授权，或正在限流冷却）。
pub(super) enum Acquired {
    Tokens { tokens: Tokens, from_cache: bool },
    Verdict(crate::executor::Verdict),
}

/// 登录失败的对外文案。界面上直接展示 `runs.detail`，所以 429 要说清是限流，
/// 而不是把上游原始字符串（`登录异常: HTTP 429 Too Many Requests`）原样抛给用户；
/// HTTP 状态码仍保留，排查与既有断言都认它。
fn login_failure(prefix: &str, e: &anyhow::Error) -> String {
    if e.downcast_ref::<RateLimited>().is_some() {
        format!("{prefix}被上游限流（HTTP 429），稍后按冷却时间自动重试")
    } else {
        format!("{prefix}{e}")
    }
}

/// 登录失败后等多久再试（秒）。429 额外把当前出口记为冷却（其它出口不受影响）。
fn login_retry_wait(cfg: &Config, egress: &str, now: i64, e: &anyhow::Error) -> i64 {
    let Some(limited) = e.downcast_ref::<RateLimited>() else {
        return LOGIN_RETRY_SECS;
    };
    let wait = limited
        .retry_after
        .unwrap_or(RATE_LIMIT_MIN_SECS)
        .clamp(RATE_LIMIT_MIN_SECS, RETRY_CAP_SECS);
    cfg.zepp_cooldown.trip(egress, now, wait);
    wait
}

/// 取得一套 Zepp 令牌需要的身份与凭据。缓存按 `(租户, 设备, 凭据主体)` 隔离。
pub(super) struct LoginTarget<'a> {
    pub(super) subject: &'a str,
    pub(super) device_id: Option<i64>,
    pub(super) username: &'a str,
    pub(super) password: &'a str,
}

/// 取得一套可用的 Zepp 令牌：优先用缓存（`app_token/user_id`），没有才完整登录。
///
/// 完整登录受全站互斥与冷却保护：一个请求撞到 429 之后，冷却期内的其它 Zepp 作业
/// 直接排后重试，不再发登录请求。登录成功后立即写缓存，并清除冷却。
pub(super) async fn acquire_tokens(
    pool: &SqlitePool,
    keys: &crate::crypto::Keyring,
    cfg: &Config,
    tenant: crate::models::TenantId,
    target: &LoginTarget<'_>,
    egress: &Egress,
) -> Result<Acquired> {
    if let Some(device_id) = target.device_id
        && let Some(tokens) = token_cache::load(pool, keys, tenant, device_id, target.subject).await
    {
        return Ok(Acquired::Tokens {
            tokens,
            from_cache: true,
        });
    }
    login_fresh(pool, keys, cfg, tenant, target, egress).await
}

/// 缓存令牌失效时调用：先用缓存的 `login_token` 轻量续取 `app_token`（不碰密码登录），
/// 续不到才完整登录。续取成功同样算缓存命中，沿用同一份 `from_cache` 语义。
pub(super) async fn refresh_or_login(
    pool: &SqlitePool,
    keys: &crate::crypto::Keyring,
    cfg: &Config,
    tenant: crate::models::TenantId,
    target: &LoginTarget<'_>,
    cached: &Tokens,
    egress: &Egress,
) -> Result<Acquired> {
    match refresh_cached_tokens(pool, keys, cfg, tenant, target, cached, egress).await? {
        Refreshed::Tokens(tokens) => Ok(Acquired::Tokens {
            tokens,
            from_cache: true,
        }),
        Refreshed::Verdict(v) => Ok(Acquired::Verdict(v)),
        Refreshed::Stale => login_fresh(pool, keys, cfg, tenant, target, egress).await,
    }
}

/// 完整登录：账号密码 → access code → `app_token/user_id/login_token` → 写缓存。
///
/// 互斥与冷却都按出口隔离：同一出口同一时刻只放一个作业完整登录，撞到 429 只冷却
/// 这个出口，其它出口的账号照常登录。
async fn login_fresh(
    pool: &SqlitePool,
    keys: &crate::crypto::Keyring,
    cfg: &Config,
    tenant: crate::models::TenantId,
    target: &LoginTarget<'_>,
    egress: &Egress,
) -> Result<Acquired> {
    let ep = &cfg.zepp;
    let LoginTarget {
        subject,
        device_id,
        username,
        password,
    } = target;
    let device_id = *device_id;
    // 拿到该出口的锁之后再看冷却：避免排队期间别人刚撞了 429，这里还照着旧判断发请求
    let gate = cfg.zepp_cooldown.gate(egress.id());
    let _gate = gate.lock().await;
    let now = chrono::Utc::now().timestamp();
    if let Some(wait) = cfg.zepp_cooldown.remaining(egress.id(), now) {
        return Ok(Acquired::Verdict(Verdict::Retry {
            after: wait,
            detail: format!(
                "Zepp 登录接口被上游限流，出口 {} 冷却中：{} 分钟后再试",
                egress.id(),
                (wait + 59) / 60
            ),
        }));
    }
    let code = match login_access_token(ep, egress.client(), username, password).await {
        Ok(c) => c,
        Err(e) if e.to_string().contains("登录失败") => {
            return Ok(Acquired::Verdict(Verdict::NeedsAuth {
                detail: format!("Zepp 登录被拒绝：{e}"),
            }));
        }
        Err(e) => {
            let after = login_retry_wait(cfg, egress.id(), now, &e);
            return Ok(Acquired::Verdict(Verdict::Retry {
                after,
                detail: login_failure("Zepp 登录没成功：", &e),
            }));
        }
    };
    let tokens = match grant_login_tokens(ep, egress.client(), &code, username).await {
        Ok(t) => t,
        Err(e) => {
            let after = login_retry_wait(cfg, egress.id(), now, &e);
            return Ok(Acquired::Verdict(Verdict::Retry {
                after,
                detail: login_failure("Zepp 客户端登录失败：", &e),
            }));
        }
    };
    cfg.zepp_cooldown.clear(egress.id());
    if let Some(device_id) = device_id
        && let Err(e) = token_cache::save(pool, keys, tenant, device_id, subject, &tokens).await
    {
        // 缓存写不进去不影响这一次刷步（令牌已在手里），下次再完整登录一次而已
        tracing::warn!("账号 {device_id}:{subject} Zepp 登录令牌缓存写入失败: {e:#}");
    }
    Ok(Acquired::Tokens {
        tokens,
        from_cache: false,
    })
}

pub(super) async fn login_access_token(
    ep: &ZeppEndpoints,
    client: &reqwest::Client,
    user: &str,
    password: &str,
) -> Result<String> {
    let form: [(&str, String); 7] = [
        ("emailOrPhone", normalize_user(user)),
        ("password", password.to_string()),
        ("state", "REDIRECTION".into()),
        ("client_id", "HuaMi".into()),
        ("country_code", "CN".into()),
        ("token", "access".into()),
        (
            "redirect_uri",
            "https://s3-us-west-2.amazonaws.com/hm-registration/successsignin.html".into(),
        ),
    ];
    let plaintext = form
        .iter()
        .map(|(k, v)| {
            format!(
                "{}={}",
                url::form_urlencoded::byte_serialize(k.as_bytes()).collect::<String>(),
                url::form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>()
            )
        })
        .collect::<Vec<_>>()
        .join("&")
        .into_bytes();
    let cipher = encrypt_login(&plaintext)?;

    let resp = client
        .post(format!("{}/v2/registrations/tokens", ep.api_user))
        .header(
            "content-type",
            "application/x-www-form-urlencoded; charset=UTF-8",
        )
        .header("user-agent", UA_LOGIN)
        .header("app_name", "com.xiaomi.hm.health")
        .header("appname", "com.xiaomi.hm.health")
        .header("appplatform", "android_phone")
        .header("x-hm-ekv", "1")
        .header("hm-privacy-ceip", "false")
        .body(cipher)
        .send()
        .await?;
    if resp.status().as_u16() == 429 {
        return Err(anyhow::Error::new(RateLimited {
            retry_after: retry_after_secs(&resp),
        }));
    }
    if resp.status().as_u16() != 303 {
        return Err(anyhow!("登录异常: HTTP {}", resp.status()));
    }
    let location = resp
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| anyhow!("登录响应缺少 Location 头"))?
        .to_string();
    if let Some(err) = extract_param(&location, "error") {
        return Err(anyhow!("登录失败: error={err}"));
    }
    extract_param(&location, "access").ok_or_else(|| anyhow!("Location 中找不到 access code"))
}

/// 缓存令牌失效后的轻量续取结果。
pub(super) enum Refreshed {
    /// 用缓存的 `login_token` 换到了新的 `app_token`（已写回缓存）。
    Tokens(Tokens),
    /// `login_token` 缺失或已失效：只能走完整登录。
    Stale,
    /// 续取本身遇到限流或网络错误：直接给结论，不再碰登录接口。
    Verdict(crate::executor::Verdict),
}

/// 缓存的 `app_token` 失效时，先用 `login_token` 调 `app_tokens` 换新 `app_token`，
/// 不碰密码登录接口（那个接口按出口 IP 严格限流）。换不到再让调用方完整登录。
pub(super) async fn refresh_cached_tokens(
    pool: &SqlitePool,
    keys: &crate::crypto::Keyring,
    cfg: &Config,
    tenant: crate::models::TenantId,
    target: &LoginTarget<'_>,
    cached: &Tokens,
    egress: &Egress,
) -> Result<Refreshed> {
    let Some(login_token) = cached.login_token.as_deref() else {
        return Ok(Refreshed::Stale);
    };
    let now = chrono::Utc::now().timestamp();
    let app_token = match renew_app_token(&cfg.zepp, egress.client(), login_token).await {
        Ok(Some(t)) => t,
        Ok(None) => return Ok(Refreshed::Stale),
        Err(e) => {
            let after = login_retry_wait(cfg, egress.id(), now, &e);
            return Ok(Refreshed::Verdict(Verdict::Retry {
                after,
                detail: login_failure("Zepp 令牌续取没成功：", &e),
            }));
        }
    };
    let mut next = cached.clone();
    next.app_token = app_token;
    if let Some(device_id) = target.device_id
        && let Err(e) =
            token_cache::save(pool, keys, tenant, device_id, target.subject, &next).await
    {
        tracing::warn!(
            "账号 {device_id}:{} Zepp 续取令牌缓存写入失败: {e:#}",
            target.subject
        );
    }
    Ok(Refreshed::Tokens(next))
}

/// 用 `login_token` 向轻量接口换一个新的 `app_token`（不经过密码登录）。
/// `Ok(None)` 表示 `login_token` 已失效，调用方应回退完整登录。
async fn renew_app_token(
    ep: &ZeppEndpoints,
    client: &reqwest::Client,
    login_token: &str,
) -> Result<Option<String>> {
    let resp = client
        .get(format!("{}/v1/client/app_tokens", ep.account_cn))
        .query(&[
            ("app_name", "com.xiaomi.hm.health"),
            (
                "dn",
                "api-user.huami.com,api-mifit.huami.com,app-analytics.huami.com",
            ),
            ("login_token", login_token),
        ])
        .header("User-Agent", "MiFit/5.3.0 (iPhone; iOS 14.7.1; Scale/3.00)")
        .send()
        .await?;
    if resp.status().as_u16() == 429 {
        return Err(anyhow::Error::new(RateLimited {
            retry_after: retry_after_secs(&resp),
        }));
    }
    if resp.status().as_u16() != 200 {
        tracing::warn!("Zepp 续取 app_token 返回 HTTP {}", resp.status());
        return Ok(None);
    }
    let body: Value = match resp.json().await {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!("Zepp 续取 app_token 响应不是 JSON: {e}");
            return Ok(None);
        }
    };
    if body["result"].as_str() != Some("ok") {
        return Ok(None);
    }
    Ok(body["token_info"]["app_token"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string))
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Tokens {
    pub(super) app_token: String,
    pub(super) user_id: String,
    /// 登录第二步返回的长期令牌，用于 `app_token` 失效时走轻量续取（不碰密码登录）。
    /// 旧缓存没有这个字段，缺省为 `None`，下次完整登录后补上。
    #[serde(default)]
    pub(super) login_token: Option<String>,
}

pub(super) async fn grant_login_tokens(
    ep: &ZeppEndpoints,
    client: &reqwest::Client,
    code: &str,
    user: &str,
) -> Result<Tokens> {
    let is_phone = !user.trim().contains('@');
    let mut form = vec![
        ("app_name", "com.xiaomi.hm.health".to_string()),
        ("app_version", "6.14.0".into()),
        ("code", code.to_string()),
        ("country_code", "CN".into()),
        ("device_id", uuid::Uuid::new_v4().to_string()),
    ];
    if is_phone {
        form.push(("device_model", "phone".into()));
        form.push(("grant_type", "access_token".into()));
        form.push(("third_name", "huami_phone".into()));
    } else {
        for (k, v) in [
            ("device_model", "android_phone"),
            (
                "dn",
                "account.zepp.com,api-user.zepp.com,api-mifit.zepp.com,api-watch.zepp.com,app-analytics.zepp.com,api-analytics.huami.com,auth.zepp.com",
            ),
            ("grant_type", "access_token"),
            ("lang", "zh_CN"),
            ("os_version", "1.5.0"),
            ("source", "com.xiaomi.hm.health:6.14.0:50818"),
            ("third_name", "email"),
            // 上游这里带了一个奇怪的 key "allow_registration="，值 false
            ("allow_registration=", "false"),
        ] {
            form.push((k, v.into()));
        }
    }
    let resp = client
        .post(format!("{}/v2/client/login", ep.account))
        .header("app_name", "com.xiaomi.hm.health")
        .header("appname", "com.xiaomi.hm.health")
        .header("cv", "50818_6.14.0")
        .header("v", "2.0")
        .header("appplatform", "android_phone")
        .header("accept-language", "zh-CN")
        .header(
            "content-type",
            "application/x-www-form-urlencoded; charset=UTF-8",
        )
        .form(&form)
        .send()
        .await?;
    if resp.status().as_u16() == 429 {
        return Err(anyhow::Error::new(RateLimited {
            retry_after: retry_after_secs(&resp),
        }));
    }
    let body: Value = resp.json().await.context("登录响应不是 JSON")?;
    if body["result"].as_str() != Some("ok") {
        return Err(anyhow!(
            "客户端登录失败: {}",
            body["message"].as_str().unwrap_or("未知原因")
        ));
    }
    Ok(Tokens {
        app_token: body["token_info"]["app_token"]
            .as_str()
            .ok_or_else(|| anyhow!("缺少 app_token"))?
            .to_string(),
        // 接口历史上返回数字；万一返回字符串，去掉引号，别把引号带进后续请求
        user_id: match &body["token_info"]["user_id"] {
            Value::Number(n) => n.to_string(),
            Value::String(s) => s.trim().trim_matches('"').to_string(),
            _ => return Err(anyhow!("缺少 user_id")),
        },
        login_token: body["token_info"]["login_token"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_after_only_accepts_positive_seconds() {
        assert_eq!(parse_retry_after(Some("120")), Some(120));
        assert_eq!(parse_retry_after(Some(" 60 ")), Some(60));
        assert_eq!(parse_retry_after(Some("0")), None, "0 秒当作没给");
        assert_eq!(parse_retry_after(Some("-5")), None);
        assert_eq!(
            parse_retry_after(Some("Wed, 21 Oct 2026 07:28:00 GMT")),
            None
        );
        assert_eq!(parse_retry_after(None), None);
    }

    #[test]
    fn rate_limited_keeps_the_old_message() {
        let e = anyhow::Error::new(RateLimited { retry_after: None });
        assert_eq!(e.to_string(), "登录异常: HTTP 429 Too Many Requests");
    }

    #[test]
    fn cached_tokens_without_login_token_still_deserialize() {
        // 0017 时期的旧缓存只有 app_token/user_id：缺 login_token 按 None 处理，
        // 下次完整登录后补上
        let old: Tokens = serde_json::from_str(r#"{"app_token":"app","user_id":"42"}"#).unwrap();
        assert_eq!(old.app_token, "app");
        assert_eq!(old.user_id, "42");
        assert!(old.login_token.is_none(), "旧缓存缺省为 None，不报错");

        let fresh: Tokens =
            serde_json::from_str(r#"{"app_token":"app","user_id":"42","login_token":"lt"}"#)
                .unwrap();
        assert_eq!(fresh.login_token.as_deref(), Some("lt"));
    }
}
