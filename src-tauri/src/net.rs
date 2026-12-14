//! 桌面端出网：跟随 Windows 的系统代理。
//!
//! 为什么需要这一层：签到执行走的是 WebView2 里的 `fetch`，它天然跟随系统
//! 代理；而 reqwest **只读 `HTTP_PROXY`/`HTTPS_PROXY` 环境变量，不读 Windows
//! 的 Internet Settings**。于是同一台机器上会出现很割裂的现象 —— 浏览器能打开
//! 站点，探测/云端同步/令牌签到/刷步却报「连不上」。这不是站点的问题。
//!
//! 策略是**兜底而不是覆盖**：先按 reqwest 的默认方式（环境变量或直连）发一次，
//! 真的连不上才换系统代理重试。理由有两条：
//!
//! - 代理软件异常退出会留下 `ProxyEnable=1` 的残留，一上来就走代理会把本来
//!   能直连的站点拖死；
//! - 用户多半只在国内站点签到，直连能通就没必要绕一圈。
//!
//! 重试只在 `is_connect` 时触发（连接/TLS 握手都没建立起来，请求尚未发给应用层），
//! 所以对「只回查不重发」的签到提交也是安全的。

use reqwest::blocking::{Client, RequestBuilder, Response};

/// 把 Internet Settings 里的 `ProxyServer` 读成 reqwest 认的地址。
///
/// WinINET 里这个值有三种常见写法，都要认：
/// `127.0.0.1:7897`、`http://127.0.0.1:7897`、`http=a:1;https=b:2`。
/// 同一个代理同时代理 http 与 https 是最常见的情况，所以优先挑 `https`。
///
/// 只有 `system_proxy` 的 Windows 分支会调它，所以非 Windows 下也必须一起裁掉：
/// mac 门禁是 `clippy -D warnings`，留着就是两条 dead_code 错误。测试要在所有平台
/// 都能跑，故用 `any(windows, test)`。
#[cfg(any(windows, test))]
fn pick_proxy(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    // 整个值就是一个地址（可能自带协议头）
    if !raw.contains('=') {
        return Some(with_scheme(raw));
    }
    // 按协议分列：`http=a:1;https=b:2;socks=c:3`
    for want in ["https", "http"] {
        let hit = raw.split(';').find_map(|part| {
            let (k, v) = part.split_once('=')?;
            (k.trim().eq_ignore_ascii_case(want) && !v.trim().is_empty()).then(|| v.trim())
        });
        if let Some(addr) = hit {
            return Some(with_scheme(addr));
        }
    }
    None
}

#[cfg(any(windows, test))]
fn with_scheme(addr: &str) -> String {
    if addr.contains("://") {
        addr.to_string()
    } else {
        format!("http://{addr}")
    }
}

#[cfg(windows)]
fn read_settings() -> Option<(bool, String)> {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings")
        .ok()?;
    // 开关偶尔被写成字符串，两种都接住
    let enabled = match key.get_value::<u32, _>("ProxyEnable") {
        Ok(v) => v != 0,
        Err(_) => key
            .get_value::<String, _>("ProxyEnable")
            .map(|v| v.trim() == "1")
            .unwrap_or(false),
    };
    let server: String = key.get_value("ProxyServer").unwrap_or_default();
    Some((enabled, server))
}

/// 这台机器的系统代理，`None` 表示没有可用的固定代理。
///
/// PAC（`AutoConfigURL`）不算在内：那是个脚本，翻译不成一个地址。这类机器
/// 退回到「直连 + 环境变量」的原有行为，不会比现在更差。
#[cfg(windows)]
pub fn system_proxy() -> Option<String> {
    let (enabled, server) = read_settings()?;
    if !enabled {
        return None;
    }
    pick_proxy(&server)
}

#[cfg(not(windows))]
pub fn system_proxy() -> Option<String> {
    None
}

/// 带系统代理回退的阻塞客户端。
///
/// 先按默认设置发；只在连接没建立起来（[`reqwest::Error::is_connect`]）且系统配置了
/// 代理时，用系统代理重建请求再试一次。`configure` 会作用于两个客户端
/// （超时、重定向策略、UA 等必须一致）。
pub struct FallbackClient {
    direct: Client,
    fallback: Option<Client>,
}

impl FallbackClient {
    pub fn blocking(
        configure: impl Fn(reqwest::blocking::ClientBuilder) -> reqwest::blocking::ClientBuilder,
    ) -> Result<Self, reqwest::Error> {
        let direct = configure(Client::builder()).build()?;
        let fallback = system_proxy().and_then(|addr| {
            let proxy = reqwest::Proxy::all(&addr).ok()?;
            configure(Client::builder()).proxy(proxy).build().ok()
        });
        Ok(Self { direct, fallback })
    }

    /// 发送请求；`build` 在直连失败且系统有代理时会再调一次（必须是无副作用的建请求）。
    pub fn send(
        &self,
        build: impl Fn(&Client) -> RequestBuilder,
    ) -> Result<Response, reqwest::Error> {
        match build(&self.direct).send() {
            Err(e) if e.is_connect() => match &self.fallback {
                Some(client) => match build(client).send() {
                    // 代理自己没连上目标时会回 502/503/504。这不是云端给的答复，
                    // 把最初的连接错误交回去，上层才能报「连不上」而不是「云端返回 HTTP 502」。
                    Ok(resp) if is_gateway_error(resp.status()) => Err(e),
                    other => other,
                },
                None => Err(e),
            },
            other => other,
        }
    }
}

fn is_gateway_error(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 502..=504)
}

#[cfg(test)]
mod tests {
    use super::pick_proxy;

    #[test]
    fn plain_host_port_gets_a_scheme() {
        assert_eq!(
            pick_proxy("127.0.0.1:7897"),
            Some("http://127.0.0.1:7897".into())
        );
        assert_eq!(
            pick_proxy(" http://10.0.0.2:8080 "),
            Some("http://10.0.0.2:8080".into())
        );
    }

    #[test]
    fn per_scheme_lists_prefer_https() {
        let raw = "http=10.0.0.2:8080;https=10.0.0.2:8443;socks=10.0.0.2:1080";
        assert_eq!(pick_proxy(raw), Some("http://10.0.0.2:8443".into()));
    }

    #[test]
    fn falls_back_to_http_when_https_is_absent() {
        assert_eq!(
            pick_proxy("http=10.0.0.2:8080;socks=10.0.0.2:1080"),
            Some("http://10.0.0.2:8080".into())
        );
    }

    #[test]
    fn empty_or_unknown_forms_mean_no_proxy() {
        assert_eq!(pick_proxy(""), None);
        assert_eq!(pick_proxy("   "), None);
        // 只有 socks：reqwest 能认 socks5，但这里不做协议猜测，宁可退回直连
        assert_eq!(pick_proxy("socks=10.0.0.2:1080"), None);
    }

    #[test]
    fn proxy_gateway_error_is_reported_as_connect_failure() {
        use super::FallbackClient;
        use std::io::{Read, Write};
        use std::net::TcpListener;

        // 假代理：不管请求什么都回 502 —— 模拟代理连不上目标的样子
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = s.read(&mut buf);
                let _ = s.write_all(
                    b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        });
        let direct = reqwest::blocking::Client::builder().build().unwrap();
        let proxy = reqwest::blocking::Client::builder()
            .proxy(reqwest::Proxy::all(format!("http://{addr}")).unwrap())
            .build()
            .unwrap();
        let client = FallbackClient {
            direct,
            fallback: Some(proxy),
        };
        // 127.0.0.1:1 必然连不上；代理回的 502 不应冒充云端的答复
        let err = client.send(|c| c.get("http://127.0.0.1:1/")).unwrap_err();
        assert!(err.is_connect(), "得到: {err}");
    }
}
