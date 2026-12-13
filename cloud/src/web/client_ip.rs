//! 从请求里取出真实的客户端 IP。
//!
//! 部署形态是「Caddy 反代 → 应用」，应用看到的 TCP 对端永远是 `127.0.0.1`。
//! 真实来源只在 `X-Forwarded-For` 里，而**这个头可以被客户端随意伪造**，
//! 所以取值必须按「信任链」来，不能直接拿第一个。
//!
//! 规则：
//! - 只有连上来的是**回环地址**（即 Caddy）时才读 `X-Forwarded-For`。
//!   如果哪天应用被直接暴露到公网，伪造的头一律不认。
//! - 从右往左取第一个**不在可信代理列表里**的地址。
//!   Caddy 的做法是把自己看到的对端**追加**到最右，所以最右边是可信的，
//!   越靠左越可能由客户端伪造。
//! - 解析不出来就返回 `None`，调用方据此降级（例如按邮箱而不是 IP 计数），
//!   绝不退化成「所有请求共用同一个 key」——那会让限流互相误伤。

use axum::http::HeaderMap;
use std::net::{IpAddr, SocketAddr};

/// 可信代理：应用只可能从这些地址收到连接。
///
/// 覆盖三种部署形态：
/// - `127.0.0.1` / `::1` —— Caddy 与应⽤同机、走回环反代
/// - `172.16.0.0/12` 网段 —— 应用跑在 Docker 容器里，Caddy 在宿主机，
///   对端是 docker 网桥（实测 `172.18.0.1`）。这是当前的真实形态。
const TRUSTED_PROXIES: &[&str] = &["127.0.0.1", "::1"];

fn is_trusted(ip: IpAddr) -> bool {
    let s = ip.to_string();
    if TRUSTED_PROXIES.contains(&s.as_str()) {
        return true;
    }
    // Docker 默认网桥在 172.17~172.31，用私有段判断比硬编码单个地址稳。
    // 这些地址外部无法伪造来源，把它们当「可信代理」是安全的。
    matches!(ip, IpAddr::V4(v4) if v4.octets()[0] == 172 && (16..=31).contains(&v4.octets()[1]))
}

/// 从请求头解析客户端 IP。`peer` 是 TCP 层的真实对端。
pub fn client_ip(peer: Option<SocketAddr>, headers: &HeaderMap) -> Option<IpAddr> {
    let peer_ip = peer.map(|s| s.ip());

    // 对端不是已知代理：它自己就是客户端，别的头一概不信。
    let from_proxy = match peer_ip {
        Some(ip) if is_trusted(ip) => true,
        // 拿不到对端信息（例如测试里没有 ConnectInfo）时按「来自代理由」处理，
        // 因为生产部署必然在 Caddy 后面；伪造风险由下面的右→左扫描承担。
        None => true,
        Some(_) => false,
    };

    if from_proxy && has_forwarded(headers) {
        // 有 XFF 头就**只认**它解析出来的结果：解析不出来说明链是脏的或
        // 全是可信代理，这时返回 None 让调用方降级，绝不能退回 peer。
        // 退回 peer 会让「所有来源都变成 127.0.0.1」，限流就此失效。
        if let Some(ip) = forwarded_client(headers) {
            return Some(ip);
        }
        // 解析不出来时，如果对端本身不是代理，它仍是有意义的信息。
        return match peer_ip {
            Some(ip) if !is_trusted(ip) => Some(ip),
            _ => None,
        };
    }

    peer_ip
}

fn has_forwarded(headers: &HeaderMap) -> bool {
    headers.contains_key("x-forwarded-for")
}

/// 右→左扫描 `X-Forwarded-For`，返回第一个非可信代理的地址。
fn forwarded_client(headers: &HeaderMap) -> Option<IpAddr> {
    // 多行 XFF 按规范等价于逗号拼接，全部展开后统一处理。
    let mut chain: Vec<&str> = Vec::new();
    for value in headers.get_all("x-forwarded-for") {
        let Ok(s) = value.to_str() else { continue };
        chain.extend(s.split(',').map(str::trim).filter(|p| !p.is_empty()));
    }
    if chain.is_empty() {
        return None;
    }

    for part in chain.iter().rev() {
        // 去掉可能带的端口（IPv4:port）与方括号（[IPv6]:port）
        let host = part.rsplit_once(':').map_or(*part, |(h, tail)| {
            if tail.chars().all(|c| c.is_ascii_digit()) {
                h
            } else {
                part
            }
        });
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let Ok(ip) = host.parse::<IpAddr>() else {
            // 解析不了就继续往左找；整条链都解析不了则返回 None。
            continue;
        };
        if !is_trusted(ip) {
            return Some(ip);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn hdr(v: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("x-forwarded-for", HeaderValue::from_str(v).unwrap());
        h
    }

    fn loopback() -> Option<SocketAddr> {
        Some("127.0.0.1:5000".parse().unwrap())
    }

    #[test]
    fn takes_real_ip_from_forwarded_chain() {
        assert_eq!(
            client_ip(loopback(), &hdr("203.0.113.9")),
            Some("203.0.113.9".parse().unwrap())
        );
    }

    /// 客户端伪造的左侧地址必须被忽略，取最右边那个真实来源。
    #[test]
    fn ignores_spoofed_leftmost_entries() {
        // 客户端自己塞了 1.2.3.4，Caddy 把真实来源追加在右边。
        let ip = client_ip(loopback(), &hdr("1.2.3.4, 203.0.113.9"));
        assert_eq!(
            ip,
            Some("203.0.113.9".parse().unwrap()),
            "从左往右取会拿到伪造值"
        );
    }

    /// 整条链都是可信代理时，返回 None 而不是随便挑一个。
    #[test]
    fn all_trusted_returns_none() {
        assert_eq!(client_ip(loopback(), &hdr("127.0.0.1, 127.0.0.1")), None);
    }

    /// 对端不是回环：XFF 一律不信，用对端地址。
    #[test]
    fn untrusted_peer_ignores_forwarded_header() {
        let peer: SocketAddr = "198.51.100.7:4000".parse().unwrap();
        assert_eq!(
            client_ip(Some(peer), &hdr("1.2.3.4")),
            Some("198.51.100.7".parse().unwrap())
        );
    }

    /// 没有 XFF 时退回对端地址。
    #[test]
    fn falls_back_to_peer_without_header() {
        assert_eq!(
            client_ip(loopback(), &HeaderMap::new()),
            Some("127.0.0.1".parse().unwrap())
        );
    }

    /// 带端口的写法要能解析出来。
    #[test]
    fn strips_port_suffix() {
        assert_eq!(
            client_ip(loopback(), &hdr("203.0.113.9:51820")),
            Some("203.0.113.9".parse().unwrap())
        );
    }

    /// 全是垃圾时返回 None，不能 panic。
    #[test]
    fn garbage_returns_none() {
        assert_eq!(client_ip(loopback(), &hdr("not-an-ip, ???")), None);
    }

    /// 容器部署：对端是 docker 网桥 172.18.0.1，必须仍能读到 XFF。
    ///
    /// 这是线上真实形态（Caddy 在宿主机、应用在容器里）。若把 172.x 当成
    /// 不可信对端，XFF 会被忽略，所有人都会被认成 172.18.0.1 而共用同一个限流桶。
    #[test]
    fn docker_bridge_peer_still_reads_forwarded_header() {
        let peer: SocketAddr = "172.18.0.1:40000".parse().unwrap();
        assert_eq!(
            client_ip(Some(peer), &hdr("203.0.113.77")),
            Some("203.0.113.77".parse().unwrap()),
            "容器网桥必须被视为可信代理"
        );
    }

    /// 172.16~172.31 之外的相邻地址不该被误判成 docker 网桥。
    #[test]
    fn adjacent_172_ranges_are_not_trusted() {
        for bad in ["172.15.0.1", "172.32.0.1"] {
            let peer: SocketAddr = format!("{bad}:4000").parse().unwrap();
            assert_eq!(
                client_ip(Some(peer), &hdr("203.0.113.77")),
                Some(bad.parse().unwrap()),
                "{bad} 不应被视为可信代理"
            );
        }
    }
}
