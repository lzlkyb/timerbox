use super::*;

pub(super) async fn login_access_token(
    ep: &ZeppEndpoints,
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

    let resp = client()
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

pub(super) struct Tokens {
    pub(super) app_token: String,
    pub(super) user_id: String,
}

pub(super) async fn grant_login_tokens(
    ep: &ZeppEndpoints,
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
    let resp = client()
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
    })
}
