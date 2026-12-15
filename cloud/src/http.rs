//! 出站 HTTP：统一超时、不跟随重定向、拦住内网地址。
//!
//! 云端执行器要访问租户提供的站点地址。这些地址不是可信输入：
//! 先解析，只连公网地址，并把解析结果钉进客户端，避免 DNS 重绑定绕过检查。
//! 测试与本地开发用 `allow_private` 放行回环地址。

use anyhow::{Context, Result, bail};
use reqwest::Client;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use url::Url;

/// 每个作业都新建 Client 会重新解析 DNS、重建连接池与 TLS 配置（rustls 纯软件实现，
/// 在 1 vCPU 上是重操作），复用它能把连接留给下一次请求。
///
/// 缓存 60 秒后到期重建：既保留「DNS 解析结果钉进客户端防重绑定」的防护
/// （解析结果不会被长期信任），也限制内存里客户端/连接的数量。
const CLIENT_TTL: Duration = Duration::from_secs(60);
const CLIENT_CACHE_MAX: usize = 128;

struct CachedClient {
    expires_at: Instant,
    client: Client,
    url: Url,
}

type CacheKey = (String, bool);

fn cache() -> &'static Mutex<HashMap<CacheKey, CachedClient>> {
    static CACHE: OnceLock<Mutex<HashMap<CacheKey, CachedClient>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_get(key: &CacheKey, now: Instant) -> Option<(Client, Url)> {
    let mut map = cache().lock().unwrap_or_else(|e| e.into_inner());
    match map.get(key) {
        Some(entry) if entry.expires_at > now => Some((entry.client.clone(), entry.url.clone())),
        Some(_) => {
            map.remove(key);
            None
        }
        None => None,
    }
}

fn cache_put(key: CacheKey, client: Client, url: Url, now: Instant) {
    let mut map = cache().lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|_, entry| entry.expires_at > now);
    // 到期清理后仍超过上限：踢掉一个最老的，避免被大量不同站点撑爆内存
    while map.len() >= CLIENT_CACHE_MAX {
        let Some(oldest) = map
            .iter()
            .min_by_key(|(_, entry)| entry.expires_at)
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        map.remove(&oldest);
    }
    map.insert(
        key,
        CachedClient {
            expires_at: now + CLIENT_TTL,
            client,
            url,
        },
    );
}

pub async fn client_for(origin: &str, allow_private: bool) -> Result<(Client, Url)> {
    let key = (origin.to_string(), allow_private);
    let now = Instant::now();
    if let Some(hit) = cache_get(&key, now) {
        return Ok(hit);
    }
    let (client, url) = build_client(origin, allow_private).await?;
    cache_put(key, client.clone(), url.clone(), now);
    Ok((client, url))
}

async fn build_client(origin: &str, allow_private: bool) -> Result<(Client, Url)> {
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

    /// 缓存命中复用同一个客户端，但超过 TTL 必须失效重新解析 DNS。
    #[tokio::test]
    async fn cached_clients_expire_after_ttl() {
        // 用独立端口，避免和上面用例共享全局缓存键
        let origin = "http://127.0.0.1:39999";
        let key = (origin.to_string(), true);
        let (client, url) = client_for(origin, true).await.unwrap();
        let t0 = Instant::now();
        cache_put(key.clone(), client, url.clone(), t0);

        let (hit, hit_url) = cache_get(&key, t0 + Duration::from_secs(30)).expect("TTL 内应命中");
        assert_eq!(hit_url, url);
        drop(hit);
        assert!(
            cache_get(&key, t0 + Duration::from_secs(61)).is_none(),
            "超过 60 秒必须重新解析，不能长期信任旧的 DNS 结果"
        );
        // 再次请求会重建并重新入缓存
        let (again, again_url) = client_for(origin, true).await.unwrap();
        assert_eq!(again_url, url);
        drop(again);
        assert!(cache_get(&key, Instant::now()).is_some());
    }
}
