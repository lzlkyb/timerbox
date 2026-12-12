//! 只在 App 或小程序里签到的站点。
//!
//! 这一层不解决签到，它的价值是**把「做不到」说清楚**。用户粘一个京东链接进来，
//! 过去得到的是「不是支持的站点类型」，现在得到的是「京东的签到在 App 里，
//! 浏览器工具做不到」——前者让人以为再换个链接就行，后者让人知道该换个工具。
//!
//! 判定必须在发请求之前完成：这些站点没有可探测的签到接口，白跑一趟网络既慢
//! 又可能触发风控。表里只放公开可查、签到入口确实在移动端的服务；不确定的不写，
//! 宁可让它走通用的「认不出」分支。

use crate::checkin::template::is_public_host;

/// 一个「签到只在移动端」的服务。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppOnly {
    /// 服务名，用来把话说得像人话
    pub service: &'static str,
    /// 签到入口在哪、为什么浏览器做不到
    pub note: &'static str,
}

/// 域名 → 服务。子域按后缀匹配（`passport.jd.com` 也算京东），
/// 但 `notjd.com` 不会命中 `jd.com`。
const APP_ONLY: &[(&str, AppOnly)] = &[
    (
        "jd.com",
        AppOnly {
            service: "京东",
            note: "签到在京东 App 的「我的」页，网页端没有入口，且接口带设备签名",
        },
    ),
    (
        "taobao.com",
        AppOnly {
            service: "淘宝 / 天猫",
            note: "签到在天猫 App 的会员中心，网页端没有入口，接口带签名参数",
        },
    ),
    (
        "tmall.com",
        AppOnly {
            service: "淘宝 / 天猫",
            note: "签到在天猫 App 的会员中心，网页端没有入口，接口带签名参数",
        },
    ),
    (
        "pinduoduo.com",
        AppOnly {
            service: "拼多多",
            note: "签到在拼多多 App 内，接口带反爬参数，网页端没有入口",
        },
    ),
    (
        "yangkeduo.com",
        AppOnly {
            service: "拼多多",
            note: "签到在拼多多 App 内，接口带反爬参数，网页端没有入口",
        },
    ),
    (
        "meituan.com",
        AppOnly {
            service: "美团",
            note: "签到在美团 App 内，网页端没有对应的签到入口",
        },
    ),
    (
        "douyin.com",
        AppOnly {
            service: "抖音",
            note: "签到在抖音 App 内，网页端没有入口",
        },
    ),
    (
        "kuaishou.com",
        AppOnly {
            service: "快手",
            note: "签到在快手 App 内，网页端没有入口",
        },
    ),
    (
        "xiaohongshu.com",
        AppOnly {
            service: "小红书",
            note: "签到在小红书 App 内，网页端没有入口",
        },
    ),
    (
        "weibo.com",
        AppOnly {
            service: "微博",
            note: "签到在微博 App 的「我的」页，网页端只做浏览",
        },
    ),
    (
        "bilibili.com",
        AppOnly {
            service: "哔哩哔哩",
            note: "每日经验任务与签到在移动端，网页端的任务入口不完整",
        },
    ),
    (
        "pan.baidu.com",
        AppOnly {
            service: "百度网盘",
            note: "会员签到在百度网盘 App 内，网页端没有入口",
        },
    ),
    (
        "alipan.com",
        AppOnly {
            service: "阿里云盘",
            note: "签到在阿里云盘 App 内，接口带 App 签名",
        },
    ),
    (
        "aliyundrive.com",
        AppOnly {
            service: "阿里云盘",
            note: "签到在阿里云盘 App 内，接口带 App 签名",
        },
    ),
    (
        "quark.cn",
        AppOnly {
            service: "夸克",
            note: "签到在夸克 App 内，网页端没有入口",
        },
    ),
];

/// 这个主机是不是只支持移动端签到。命中即返回服务的说明。
pub fn app_only(host: &str) -> Option<AppOnly> {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() || !is_public_host(&host) {
        return None;
    }
    APP_ONLY.iter().find_map(|(domain, info)| {
        (host == *domain || host.strip_suffix(domain).is_some_and(|p| p.ends_with('.')))
            .then_some(*info)
    })
}

/// 给用户看的结论：说清「在哪」和「为什么做不到」，并把边界讲明白。
pub fn explain(info: AppOnly) -> String {
    format!(
        "{} 的每日签到{}。本工具是用浏览器登录后替你在网页上点签到，这一类只在 App 或小程序里的签到做不到——换多少个站点模板都一样，不是模板数量的问题。",
        info.service, info.note
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_services_are_recognized_including_subdomains() {
        for (host, service) in [
            ("jd.com", "京东"),
            ("passport.jd.com", "京东"),
            ("www.taobao.com", "淘宝 / 天猫"),
            ("pan.baidu.com", "百度网盘"),
            ("WWW.BILIBILI.COM", "哔哩哔哩"),
        ] {
            let info = app_only(host).unwrap_or_else(|| panic!("{host} 应命中"));
            assert_eq!(info.service, service, "{host}");
        }
    }

    /// 后缀匹配不能变成「包含」匹配：相似域名和自建中转站都不能被误判。
    #[test]
    fn lookalike_hosts_are_not_matched() {
        for host in [
            "notjd.com",
            "jd.com.evil.example",
            "myjdcompany.com",
            "relay.example",
            "agentrouter.org",
            "localhost",
            "127.0.0.1",
        ] {
            assert!(app_only(host).is_none(), "{host} 不该被当成 App 专属站点");
        }
    }

    #[test]
    fn the_explanation_states_the_boundary_not_just_a_refusal() {
        let info = app_only("jd.com").unwrap();
        let text = explain(info);
        assert!(text.contains("App"), "要说明签到在 App 里: {text}");
        assert!(
            text.contains("不是模板数量的问题"),
            "要把边界讲明白，避免用户反复换链接: {text}"
        );
    }
}
