//! 登录链：账号密码 -> access_token -> login_token / app_token / user_id。
//! 对应上游 zepp_helper.py 的 login_access_token + grant_login_tokens。

use anyhow::{Result, anyhow};
use reqwest::redirect::Policy;
use std::collections::HashMap;
use std::time::Duration;

use crate::net::FallbackClient;
use crate::zepp::aes::encrypt_login;

fn client() -> Result<FallbackClient> {
    Ok(FallbackClient::blocking(|b| {
        b.timeout(Duration::from_secs(15))
            // 登录接口靠 303 的 Location 头传 code，必须禁止自动跟随
            .redirect(Policy::none())
    })?)
}

/// 从重定向地址里抠出 access= 后面的 code
fn extract_param(location: &str, key: &str) -> Option<String> {
    let needle = format!("{}=", key);
    let rest = location.split(&needle).nth(1)?;
    let value = rest.split('&').next()?;
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

/// 账号是邮箱或手机号；手机号（纯数字/+86）会被加上 +86 前缀。
/// 公开给配置层做账号规范化与去重，避免同一账号的两种写法被当成两个账号。
pub fn normalize_user(user: &str) -> String {
    let u = user.trim();
    if u.contains('@') || u.starts_with("+86") {
        u.to_string()
    } else {
        format!("+86{}", u.trim_start_matches("+86"))
    }
}

/// 第一步：POST 加密后的账号密码，拿 access_token（其实是 code）。
pub fn login_access_token(user: &str, password: &str) -> Result<String> {
    let user = normalize_user(user);
    let mut form: Vec<(String, String)> = vec![
        ("emailOrPhone".into(), user),
        ("password".into(), password.to_string()),
        ("state".into(), "REDIRECTION".into()),
        ("client_id".into(), "HuaMi".into()),
        ("country_code".into(), "CN".into()),
        ("token".into(), "access".into()),
        (
            "redirect_uri".into(),
            "https://s3-us-west-2.amazonaws.com/hm-registration/successsignin.html".into(),
        ),
    ];
    // urlencode + 号连接，与 PHP http_build_query 一致
    let mut pairs: Vec<String> = Vec::new();
    for (k, v) in form.drain(..) {
        pairs.push(format!(
            "{}={}",
            url::form_urlencoded::byte_serialize(k.as_bytes()).collect::<String>(),
            url::form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>()
        ));
    }
    let plaintext = pairs.join("&").into_bytes();
    let cipher = encrypt_login(&plaintext)?;

    let client = client()?;
    let resp = client.send(|c| {
        c.post("https://api-user.zepp.com/v2/registrations/tokens")
            .header(
                "content-type",
                "application/x-www-form-urlencoded; charset=UTF-8",
            )
            .header(
                "user-agent",
                "MiFit6.14.0 (M2007J1SC; Android 12; Density/2.75)",
            )
            .header("app_name", "com.xiaomi.hm.health")
            .header("appname", "com.xiaomi.hm.health")
            .header("appplatform", "android_phone")
            .header("x-hm-ekv", "1")
            .header("hm-privacy-ceip", "false")
            .body(cipher.clone())
    })?;

    if resp.status().as_u16() != 303 {
        return Err(anyhow!("登录异常: HTTP {}", resp.status()));
    }
    let location = resp
        .headers()
        .get("Location")
        .ok_or_else(|| anyhow!("登录响应缺少 Location 头"))?
        .to_str()?
        .to_string();

    if let Some(err) = extract_param(&location, "error") {
        return Err(anyhow!("登录失败: error={}", err));
    }
    extract_param(&location, "access")
        .ok_or_else(|| anyhow!("Location 中找不到 access code: {}", location))
}

#[derive(Debug, Clone)]
pub struct Tokens {
    pub login_token: String,
    pub app_token: String,
    pub user_id: String,
}

/// 第二步：用 access_token 换 login_token / app_token / user_id。
pub fn grant_login_tokens(access_token: &str, device_id: &str, is_phone: bool) -> Result<Tokens> {
    let mut form = HashMap::new();
    form.insert("app_name", "com.xiaomi.hm.health");
    form.insert("app_version", "6.14.0");
    form.insert("code", access_token);
    form.insert("country_code", "CN");
    form.insert("device_id", device_id);
    if is_phone {
        form.insert("device_model", "phone");
        form.insert("grant_type", "access_token");
        form.insert("third_name", "huami_phone");
    } else {
        form.insert("device_model", "android_phone");
        form.insert(
            "dn",
            "account.zepp.com,api-user.zepp.com,api-mifit.zepp.com,api-watch.zepp.com,app-analytics.zepp.com,api-analytics.huami.com,auth.zepp.com",
        );
        form.insert("grant_type", "access_token");
        form.insert("lang", "zh_CN");
        form.insert("os_version", "1.5.0");
        form.insert("source", "com.xiaomi.hm.health:6.14.0:50818");
        form.insert("third_name", "email");
        // 上游这里带了一个奇怪的 key "allow_registration="，值 false
        form.insert("allow_registration=", "false");
    }

    let client = client()?;
    let resp = client.send(|c| {
        c.post("https://account.huami.com/v2/client/login")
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
    })?;

    let body: serde_json::Value = resp.json()?;
    if body.get("result").and_then(|v| v.as_str()) != Some("ok") {
        return Err(anyhow!("客户端登录失败: {}", body));
    }
    let info = body
        .get("token_info")
        .ok_or_else(|| anyhow!("登录响应缺少 token_info"))?;
    let login_token = info
        .get("login_token")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("缺少 login_token"))?
        .to_string();
    let app_token = info
        .get("app_token")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("缺少 app_token"))?
        .to_string();
    let user_id = match info.get("user_id") {
        Some(serde_json::Value::Number(n)) => n.to_string(),
        Some(serde_json::Value::String(s)) => s.trim().trim_matches('"').to_string(),
        _ => return Err(anyhow!("缺少 user_id")),
    };
    if user_id.is_empty() {
        return Err(anyhow!("缺少 user_id"));
    }

    Ok(Tokens {
        login_token,
        app_token,
        user_id,
    })
}

/// 一步到位：账号密码 -> Tokens。device_id 用随机 UUID。
pub fn login(user: &str, password: &str) -> Result<Tokens> {
    let access = login_access_token(user, password)?;
    let device_id = uuid::Uuid::new_v4().to_string();
    let is_phone = !user.trim().contains('@');
    grant_login_tokens(&access, &device_id, is_phone)
}
