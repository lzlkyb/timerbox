//! 出站 HTTP：统一超时、不跟随重定向、拦住内网地址。
//!
//! 云端执行器要访问租户提供的站点地址。这些地址不是可信输入：
//! 先解析，只连公网地址，并把解析结果钉进客户端，避免 DNS 重绑定绕过检查。
//! 测试与本地开发用 `allow_private` 放行回环地址。

use anyhow::{Context, Result, bail};
use reqwest::Client;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;
use url::Url;

pub async fn client_for(origin: &str, allow_private: bool) -> Result<(Client, Url)> {
    let url = Url::parse(origin).map_err(|_| anyhow::anyhow!("站点地址不是合法 URL"))?;
    match url.scheme() {
        "https" => {}
        "http" if allow_private => {}
        _ => bail!("站点地址必须是 https"),
    }
    let host = url.host_str().context("站点地址缺少主机名")?.to_string();
    let port = url.port_or_known_default().unwrap_or(443);

    let literal = host.parse::<IpAddr>().ok();
    let addr = match literal {
        Some(ip) => SocketAddr::new(ip, port),
        None => {
            let mut addrs = tokio::net::lookup_host((host.as_str(), port))
                .await
                .map_err(|_| anyhow::anyhow!("站点地址解析失败"))?;
            addrs
                .find(|a| allow_private || is_public(a.ip()))
                .context("站点地址解析不到公网 IP")?
        }
    };
    if !allow_private && !is_public(addr.ip()) {
        bail!("站点地址指向内网，拒绝访问");
    }

    let mut builder = Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .connect_timeout(Duration::from_secs(10))
        .user_agent(concat!("TimerBox-Cloud/", env!("CARGO_PKG_VERSION")));
    if literal.is_none() {
        builder = builder.resolve(&host, addr);
    }
    let client = builder.build().context("创建 HTTP 客户端失败")?;
    Ok((client, url))
}

/// 公网地址才放行。回环、私网、链路本地、组播、保留段都不算。
fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_unspecified()
                || v4.is_documentation()
                || o[0] == 0
                || (o[0] == 100 && (64..=127).contains(&o[1]))
                // 198.18.0.0/15 是基准测试段，部分 VPN / 代理会拿它当内网用
                || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
                // 192.0.0.0/24 是 IETF 协议分配段（含 PCP/DNS anycast），不是普通主机
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || o[0] >= 240)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public(IpAddr::V4(v4));
            }
            let s = v6.segments();
            // NAT64（64:ff9b::/96）与 6to4（2002::/16）里嵌着 IPv4：按嵌进去的那个地址判断，
            // 否则拿 64:ff9b::a00:1 这种写法就能绕过内网检查
            if s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0, 0, 0, 0] {
                let v4 = Ipv4Addr::from((u32::from(s[6]) << 16) | u32::from(s[7]));
                return is_public(IpAddr::V4(v4));
            }
            if s[0] == 0x2002 {
                let v4 = Ipv4Addr::from((u32::from(s[1]) << 16) | u32::from(s[2]));
                return is_public(IpAddr::V4(v4));
            }
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
                || (s[0] == 0x2001 && s[1] == 0x0db8)
                || (s[0] == 0x2001 && s[1] & 0xfff0 == 0x0010))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_and_special_ranges_are_rejected() {
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "192.168.1.1",
            "172.16.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "224.0.0.1",
            "198.18.0.1",
            "198.19.255.254",
            "192.0.0.9",
            // 嵌着私网 IPv4 的 IPv6 写法：NAT64 与 6to4
            "64:ff9b::a00:1",
            "2002:a00:1::",
        ] {
            assert!(!is_public(ip.parse().unwrap()), "{ip} 不该放行");
        }
        for ip in [
            "1.1.1.1",
            "8.8.8.8",
            "2606:4700:4700::1111",
            // 嵌进去的是公网地址就照常放行
            "64:ff9b::808:808",
            "2002:808:808::",
        ] {
            assert!(is_public(ip.parse().unwrap()), "{ip} 应该放行");
        }
        assert!(!is_public("::ffff:127.0.0.1".parse().unwrap()));
    }

    #[tokio::test]
    async fn only_https_unless_private_is_allowed() {
        assert!(client_for("http://example.com", false).await.is_err());
        assert!(client_for("ftp://example.com", false).await.is_err());
        // 不允许内网时，回环地址直接拒绝，不会真的发请求
        assert!(client_for("http://127.0.0.1:1", false).await.is_err());
        assert!(client_for("http://127.0.0.1:1", true).await.is_ok());
    }
}
