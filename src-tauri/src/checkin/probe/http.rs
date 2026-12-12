use super::*;

/// 把用户填的地址规范成站点入口：没写协议按 https 补上，丢掉路径与查询串。
///
/// `strict`：只认公网域名上的 https，不带端口、不带用户信息段。
pub(super) fn normalize_origin(raw: &str, strict: bool) -> Result<String, String> {
    let raw = raw.trim();
    let with_scheme = if raw.contains("://") {
        raw.to_string()
    } else {
        format!("https://{raw}")
    };
    let parsed = Url::parse(&with_scheme).map_err(|_| format!("「{raw}」不是合法的网址"))?;
    let Some(host) = parsed.host_str().map(str::to_string) else {
        return Err(format!("「{raw}」里没有主机名"));
    };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("网址不能带用户名或密码".to_string());
    }
    if strict {
        if parsed.scheme() != "https" {
            return Err(format!("{host} 必须用 https 访问"));
        }
        if parsed.port().is_some() {
            return Err(format!("{host} 不能带端口"));
        }
        if !template::is_public_host(&host) {
            return Err(format!("{host} 不是公网域名，不能添加"));
        }
    } else if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!("「{raw}」不是 http 或 https 网址"));
    }
    Ok(parsed.origin().ascii_serialization())
}

/// 发一个不带凭据的 GET，读回 `(HTTP 状态, JSON 正文)`。不跟随重定向。
pub(super) fn get_json(
    client: &reqwest::blocking::Client,
    origin: &str,
    path: &str,
) -> Result<(u16, Value), String> {
    let resp = client
        .get(format!("{origin}{path}"))
        .send()
        .map_err(|e| match e.without_url() {
            e if e.is_timeout() => MSG_TIMEOUT.to_string(),
            e if e.is_connect() => MSG_UNREACHABLE.to_string(),
            e => format!("请求站点失败: {e}"),
        })?;
    if resp.status().is_redirection() {
        let to = resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|l| {
                Url::parse(l)
                    .ok()
                    .or_else(|| Url::parse(&format!("https://{l}")).ok())
            })
            .map(|u| u.host_str().unwrap_or_default().to_string())
            .unwrap_or_default();
        return Err(format!("站点把请求重定向到了别处（{to}），请改用那个地址"));
    }
    let status = resp.status().as_u16();
    let mut body = Vec::new();
    resp.take(MAX_BODY)
        .read_to_end(&mut body)
        .map_err(|e| format!("读取站点响应失败: {e}"))?;
    let json = serde_json::from_slice(&body).unwrap_or(Value::Null);
    Ok((status, json))
}
