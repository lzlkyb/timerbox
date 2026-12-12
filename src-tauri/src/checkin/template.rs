//! 站点模板：一个站点怎么签到、允许导航到哪些域、成功证据是什么。
//!
//! 模板是数据而不是代码分支。适配器只有两种动作类型（见 [`Action`]），接新站点
//! 优先加数据；站点的步骤、授权要求和成功判据都在这里版本化。
//!
//! 站点改版时先更新模板并升 `version`，运行记录里会带上当时的版本号，
//! 这样「哪一版模板在哪个站点跑出过什么结果」可以逐条对上。

use serde::Serialize;
use std::sync::OnceLock;
use url::Url;

/// 适配器协议版本。与模板版本分开记：模板改字段不必动适配器，
/// 适配器改流程也不必动每个模板。
pub const ADAPTER_VERSION: &str = "browser-v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SiteTemplate {
    /// 稳定标识，如 `agentrouter.daily-login`。任务与运行记录按它索引。
    pub id: String,
    pub version: u32,
    /// 展示名
    pub label: String,
    /// 站点 origin（scheme + 主机 + 端口）。
    ///
    /// 同时是导航白名单的口径：白名单主机必须使用与它相同的 scheme 和端口，
    /// 所以 `https://agentrouter.org:8443` 与 `http://agentrouter.org` 都会被拒绝。
    pub origin: String,
    /// 允许主框架导航到达的主机（精确匹配，不支持通配与子域）。
    /// 站点本身 + 各登录提供方的授信域。
    pub hosts: Vec<String>,
    /// 登录入口路径
    pub login_path: String,
    /// 只读会话探测：返回 `{success, data}`，只用来判断当前是否已登录。
    pub self_api: String,
    /// 账号标识与展示名在站点用户对象里的字段名。
    /// 标识用于核对「登录上的是不是绑定的那个账号」，展示名只以脱敏形式落盘。
    pub identity_id: String,
    pub identity_name: String,
    /// 站点的退出动作（官网前端「注销」调用的接口）与要清掉的 localStorage 键。
    /// 自动重登和「重新授权」都用它：两者都需要先真正退出站点会话。
    pub logout_api: String,
    pub logout_clear_keys: Vec<String>,
    pub action: Action,
    pub methods: Vec<LoginMethod>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Action {
    /// 登录触发签到：退出站点会话后重新登录，登录回调接口的响应就是回执。
    Relogin {
        /// 回执字段：`data[field] === true` 表示本次拿到了签到
        receipt_field: String,
        /// 站点「明确表示当天已签到」的 message 关键字。
        ///
        /// 留空表示尚未确认站点有这种返回 —— 此时只完成登录的一律记「待确认」，
        /// 不去猜。待真实账号实测后再补。
        already_messages: Vec<String>,
        /// 官网在签到成功时显示的提示，作为回执里的人读证据。
        receipt_text: String,
    },
    /// 独立签到动作：页面上有签到按钮，且可以回查状态。
    Click {
        page: String,
        /// 按钮文本（不区分大小写的包含匹配）
        button_text: String,
        /// 按钮调用的接口，其响应作为回执
        action_api: String,
        receipt_field: String,
        /// 状态回查
        status: StatusQuery,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StatusQuery {
    /// 只读状态接口，返回 `{success, data}`
    pub api: String,
    /// `data[field] === true` 表示当日已签到
    pub done_field: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LoginMethod {
    /// `github` / `linuxdo`
    pub id: String,
    pub label: String,
    /// 登录页按钮文本（不区分大小写的包含匹配）
    pub button_text: String,
    /// 登录回调页会调用的接口前缀，适配器在这里读取回执
    pub callback_api: String,
    /// 提供方要求人工处理的页面：出现在这些主机 + 路径上即判定需要重新授权
    pub interactive: Vec<InteractiveRule>,
    /// 授权确认页：页面停留超过宽限期仍未跳走，说明需要人工点「同意」
    pub consent: Option<ConsentRule>,
    /// 本机验收状态。只有 Windows 真机连续两个周期跑通的登录方式才置 true。
    pub verified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InteractiveRule {
    pub host: String,
    /// 路径精确匹配，或以 `/` 结尾时按前缀匹配
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConsentRule {
    pub host: String,
    pub path: String,
}

impl Action {
    /// 页面停留宽限：秒。授权确认页不会自己跳走，等这么久仍停在原地即判定。
    pub const CONSENT_GRACE_SECS: u64 = 12;

    /// 该动作是否能只读回查签到状态。
    pub fn status_query(&self) -> Option<&StatusQuery> {
        match self {
            Action::Relogin { .. } => None,
            Action::Click { status, .. } => Some(status),
        }
    }
}

impl LoginMethod {
    /// 提供方是否在这一步要求人工介入（登录、二次验证等）。
    /// 返回命中的规则描述，用于给用户看的原因。
    pub fn interactive_hit(&self, host: &str, path: &str) -> Option<&'static str> {
        self.interactive
            .iter()
            .filter(|r| r.host.eq_ignore_ascii_case(host))
            .find_map(|r| {
                r.paths
                    .iter()
                    .any(|p| path_matches(path, p))
                    .then_some("登录提供方要求登录或额外验证")
            })
    }

    /// 是否停在授权确认页上。
    pub fn on_consent_page(&self, host: &str, path: &str) -> bool {
        self.consent
            .as_ref()
            .is_some_and(|c| c.host.eq_ignore_ascii_case(host) && path.starts_with(&c.path))
    }
}

/// `pattern` 以 `/` 结尾按前缀匹配，否则必须完全相等。
///
/// 用相等而不是一律前缀：GitHub 的授权入口是 `/login/oauth/authorize`，
/// 按 `/login` 前缀匹配会把它一起当成登录页。
fn path_matches(path: &str, pattern: &str) -> bool {
    if pattern.ends_with('/') {
        path.starts_with(pattern)
    } else {
        path == pattern
    }
}

impl SiteTemplate {
    pub fn method(&self, id: &str) -> Option<&LoginMethod> {
        self.methods.iter().find(|m| m.id == id)
    }

    /// 主框架导航白名单：`Ok` 表示模板声明过这个目标。
    ///
    /// 只认精确主机名，不认子域、通配或用户信息段，所以
    /// `agentrouter.org.evil.com`、`agentrouter.org@evil.com` 都过不了。
    pub fn check_nav(&self, url: &str) -> Result<(), String> {
        let parsed = Url::parse(url).map_err(|_| format!("无法解析地址: {}", redact(url)))?;
        let origin = Url::parse(&self.origin).expect("模板 origin 必须是合法 URL");
        let scheme_ok = parsed.scheme() == origin.scheme();
        let port_ok = parsed.port_or_known_default() == origin.port_or_known_default();
        let Some(host) = parsed.host_str() else {
            return Err(format!("地址没有主机名: {}", redact(url)));
        };
        if parsed.username() != "" || parsed.password().is_some() {
            return Err(format!("地址带用户信息段: {}", redact(url)));
        }
        let host_ok = self.hosts.iter().any(|h| h.eq_ignore_ascii_case(host));
        if scheme_ok && port_ok && host_ok {
            Ok(())
        } else {
            Err(format!("导航目标不在模板声明的范围内: {}", redact(url)))
        }
    }

    /// 模板自身合法性。注册表里的模板都要过这一关（见 tests）。
    pub fn validate(&self) -> Result<(), String> {
        let origin = Url::parse(&self.origin).map_err(|_| "模板 origin 不是合法 URL")?;
        if origin.host_str().is_none_or(|h| h.is_empty()) {
            return Err("模板 origin 缺少主机名".to_string());
        }
        Ok(())
    }
}

/// 诊断记录里只留主机和路径：查询串里可能有授权码和 state。
pub fn redact(url: &str) -> String {
    match Url::parse(url) {
        Ok(u) => format!("{}{}", u.host_str().unwrap_or("?"), u.path()),
        Err(_) => "<无法解析的地址>".into(),
    }
}

/// 是否是可以出现在正式模板里的公网域名。
///
/// 生产模板的主机必须是带点的域名而不是 IP 字面量：回环、私网、链路本地地址
/// 只可能以 IP 形式出现，挡住 IP 就挡住了它们（`localhost` 另外点名）。
/// 模拟站点用的 `127.0.0.1` 只存在于测试代码里，不进注册表。
pub fn is_public_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") || !host.contains('.') {
        return false;
    }
    host.parse::<std::net::IpAddr>().is_err()
}

/// 目标是否以字面量形式指向本机或私网。
///
/// 子框架不允许加载这类地址：页面的子资源天然会去很多域，管不过来，
/// 但一个指向路由器管理页或本机服务的内嵌页面没有任何正当用途。
/// 只看字面量 —— 域名解析到内网地址（DNS 重绑定）不在这一层的防护范围内。
pub fn is_private_literal(url: &str) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let lower = host.to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") {
        return true;
    }
    // IPv6 的 host_str 带方括号
    let bare = lower.trim_start_matches('[').trim_end_matches(']');
    match bare.parse::<std::net::Ipv4Addr>() {
        Ok(ip) => {
            ip.is_loopback()
                || ip.is_private()
                || ip.is_unspecified()
                || ip.is_link_local()
                || ip.is_multicast()
                || ip.is_broadcast()
                || ip.is_documentation()
        }
        Err(_) => match bare.parse::<std::net::Ipv6Addr>() {
            Ok(ip) => {
                ip.is_loopback()
                    || ip.is_unspecified()
                    || ip.is_unicast_link_local()
                    || ip.is_multicast()
                    // fc00::/7 唯一本地地址
                    || ip.segments()[0] & 0xfe00 == 0xfc00
                    || ip
                        .to_ipv4_mapped()
                        .is_some_and(|v4| is_private_literal(&format!("http://{v4}/")))
            }
            Err(_) => false,
        },
    }
}

/// 内置模板注册表。
pub fn all() -> &'static [SiteTemplate] {
    static TEMPLATES: OnceLock<Vec<SiteTemplate>> = OnceLock::new();
    TEMPLATES.get_or_init(|| vec![agentrouter_daily_login()])
}

pub fn find(id: &str) -> Option<&'static SiteTemplate> {
    all().iter().find(|t| t.id == id).or({
        // 测试专用：模拟站点的模板只存在于测试代码里，由端到端测试临时登记。
        // 生产二进制里没有这个入口，模板只能来自内置列表。
        #[cfg(test)]
        {
            test_registry::find(id)
        }
        #[cfg(not(test))]
        {
            None
        }
    })
}

/// 仅测试编译的临时模板登记处。
#[cfg(test)]
pub(crate) mod test_registry {
    use super::SiteTemplate;
    use std::sync::{Mutex, OnceLock};

    static EXTRA: OnceLock<Mutex<Vec<&'static SiteTemplate>>> = OnceLock::new();

    fn slot() -> &'static Mutex<Vec<&'static SiteTemplate>> {
        EXTRA.get_or_init(|| Mutex::new(Vec::new()))
    }

    fn lock() -> std::sync::MutexGuard<'static, Vec<&'static SiteTemplate>> {
        slot().lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 登记一个测试模板。用完必须 [`unregister`]，否则后面的测试会查到别人的站点。
    pub fn register(tpl: &'static SiteTemplate) {
        lock().push(tpl);
    }

    pub fn unregister(tpl: &'static SiteTemplate) {
        lock().retain(|t| !std::ptr::eq(*t, tpl));
    }

    pub fn find(id: &str) -> Option<&'static SiteTemplate> {
        lock().iter().copied().find(|t| t.id == id)
    }
}

/// AgentRouter 每日签到：登录触发。
///
/// 依据全部来自公开资源（`/api/status` 的 FAQ 与登录开关、官网前端脚本）：
/// - FAQ「签到领＄25额度」：需要退出后重新登录才会到账；
/// - 官网前端在登录回调响应含 `checked_in: true` 时提示「签到成功，新增额度已到账」，
///   否则只提示「登录成功」；
/// - 注销调用 `GET /api/user/logout` 并清掉 localStorage 的 `user`。
///
/// 真实账号的跨日续登、站点日切时区、是否提供独立状态查询都还没有实测，
/// 所以 `already_messages` 留空、两种登录方式都标为未验证。
fn agentrouter_daily_login() -> SiteTemplate {
    SiteTemplate {
        id: "agentrouter.daily-login".into(),
        version: 1,
        label: "AgentRouter".into(),
        origin: "https://agentrouter.org".into(),
        hosts: vec![
            "agentrouter.org".into(),
            "github.com".into(),
            "connect.linux.do".into(),
            // LinuxDO 的登录可能落到社区主站；是否真的经过这里待实测确认
            "linux.do".into(),
        ],
        login_path: "/login".into(),
        self_api: "/api/user/self".into(),
        identity_id: "id".into(),
        identity_name: "display_name".into(),
        logout_api: "/api/user/logout".into(),
        logout_clear_keys: vec!["user".into()],
        action: Action::Relogin {
            receipt_field: "checked_in".into(),
            already_messages: Vec::new(),
            receipt_text: "签到成功，新增额度已到账".into(),
        },
        methods: vec![
            LoginMethod {
                id: "github".into(),
                label: "GitHub".into(),
                button_text: "GitHub".into(),
                callback_api: "/api/oauth/github".into(),
                // GitHub 的登录、二次验证、设备验证都在这些路径上；
                // `/login/oauth/authorize` 是授权入口，不在其中。
                interactive: vec![InteractiveRule {
                    host: "github.com".into(),
                    paths: vec![
                        "/login".into(),
                        "/session".into(),
                        "/sessions/".into(),
                        "/account_verifications".into(),
                        "/verified-device".into(),
                        "/login/device/".into(),
                        "/password_reset/".into(),
                        "/join".into(),
                    ],
                }],
                consent: Some(ConsentRule {
                    host: "github.com".into(),
                    path: "/login/oauth/authorize".into(),
                }),
                verified: false,
            },
            LoginMethod {
                id: "linuxdo".into(),
                label: "Linux DO".into(),
                button_text: "LinuxDO".into(),
                callback_api: "/api/oauth/linuxdo".into(),
                interactive: vec![
                    InteractiveRule {
                        host: "connect.linux.do".into(),
                        paths: vec!["/login".into(), "/session".into(), "/sessions/".into()],
                    },
                    InteractiveRule {
                        host: "linux.do".into(),
                        paths: vec!["/login".into(), "/session".into()],
                    },
                ],
                consent: Some(ConsentRule {
                    host: "connect.linux.do".into(),
                    path: "/oauth2/authorize".into(),
                }),
                verified: false,
            },
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tpl() -> &'static SiteTemplate {
        find("agentrouter.daily-login").expect("内置模板必须存在")
    }

    #[test]
    fn builtin_templates_are_well_formed() {
        for t in all() {
            t.validate().expect("模板 origin 合法");
            assert!(!t.methods.is_empty(), "{} 没有登录方式", t.id);
            let ids: Vec<&str> = t.methods.iter().map(|m| m.id.as_str()).collect();
            let mut dedup = ids.clone();
            dedup.sort_unstable();
            dedup.dedup();
            assert_eq!(ids, dedup, "{} 的登录方式 id 重复", t.id);
        }
    }

    /// 生产模板只允许公网域名：回环、私网、链路本地地址不可能以域名形式声明。
    #[test]
    fn builtin_templates_only_navigate_to_public_hosts() {
        for t in all() {
            let origin = Url::parse(&t.origin).unwrap();
            let host = origin.host_str().unwrap();
            assert!(
                is_public_host(host),
                "{} 的 origin 不是公网域名: {host}",
                t.id
            );
            for h in &t.hosts {
                assert!(is_public_host(h), "{} 声明了非公网主机: {h}", t.id);
            }
            for m in &t.methods {
                for r in &m.interactive {
                    assert!(is_public_host(&r.host), "{} 的登录规则主机非公网", t.id);
                }
                // 每个登录提供方都必须在白名单里，否则授权流程第一步就被拦下
                for r in &m.interactive {
                    assert!(
                        t.hosts.iter().any(|h| h == &r.host),
                        "{} 的 {} 未列入导航白名单",
                        t.id,
                        r.host
                    );
                }
            }
        }
    }

    #[test]
    fn is_public_host_rejects_ips_and_localhost() {
        assert!(is_public_host("agentrouter.org"));
        assert!(!is_public_host("127.0.0.1"));
        assert!(!is_public_host("::1"));
        assert!(!is_public_host("192.168.1.4"));
        assert!(!is_public_host("169.254.169.254"));
        assert!(!is_public_host("localhost"));
        assert!(!is_public_host("intranet"));
    }

    #[test]
    fn nav_allows_declared_hosts_on_declared_scheme_and_port() {
        let t = tpl();
        for url in [
            "https://agentrouter.org/login",
            "https://agentrouter.org/oauth/github?code=x&state=y",
            "https://github.com/login/oauth/authorize?client_id=a",
            "https://connect.linux.do/oauth2/authorize",
        ] {
            t.check_nav(url)
                .unwrap_or_else(|e| panic!("{url} 应放行: {e}"));
        }
    }

    /// 导航白名单的对抗用例：每个都是「看起来像站点、实际不是」的写法。
    #[test]
    fn nav_rejects_lookalike_and_downgraded_targets() {
        let t = tpl();
        for url in [
            "https://agentrouter.org.evil.com/login", // 后缀拼接
            "https://evil.com/agentrouter.org/login", // 路径里带站点名
            "https://agentrouter.org@evil.com/login", // 用户信息段
            "https://evil.com#agentrouter.org",       // fragment
            "https://sub.agentrouter.org/login",      // 未声明的子域
            "http://agentrouter.org/login",           // 降级到 http
            "https://agentrouter.org:8443/login",     // 非默认端口
            "https://127.0.0.1/login",                // 回环
            "https://192.168.1.4/admin",              // 私网
            "https://example.com/",                   // 无关站点
            "file:///C:/Windows/win.ini",             // 本地文件
            "chrome://settings/",                     // 浏览器内部页
        ] {
            assert!(t.check_nav(url).is_err(), "{url} 应被拒绝");
        }
    }

    #[test]
    fn private_literal_detection_covers_loopback_private_and_ipv6() {
        for url in [
            "http://127.0.0.1:8080/admin",
            "http://localhost/",
            "http://dev.localhost:3000/",
            "http://10.0.0.1/",
            "http://192.168.1.1/",
            "http://172.16.0.5/",
            "http://169.254.169.254/latest/meta-data",
            "http://0.0.0.0/",
            "http://[::1]/",
            "http://[fe80::1]/",
            "http://[fc00::1]/",
            "http://[::ffff:127.0.0.1]/",
        ] {
            assert!(is_private_literal(url), "{url} 应判为私网/回环");
        }
        for url in [
            "https://agentrouter.org/login",
            "https://github.com/session",
            "https://1.1.1.1/",
            "https://8.8.8.8/",
            "https://example.com/",
            "about:blank",
        ] {
            assert!(!is_private_literal(url), "{url} 不应判为私网/回环");
        }
    }

    #[test]
    fn redact_strips_query_and_keeps_host_path() {
        // 查询串里有授权码和 state，诊断记录不能带出去
        assert_eq!(
            redact("https://agentrouter.org/oauth/github?code=SECRET&state=S"),
            "agentrouter.org/oauth/github"
        );
    }

    /// GitHub 的授权入口不是登录页：把两者混为一谈会让正常续登被判成「需要重新授权」。
    #[test]
    fn github_authorize_entry_is_not_interactive() {
        let m = tpl().method("github").unwrap();
        assert!(
            m.interactive_hit("github.com", "/login/oauth/authorize")
                .is_none()
        );
        assert!(!m.on_consent_page("agentrouter.org", "/login/oauth/authorize"));
        for (host, path) in [
            ("github.com", "/login"),
            ("github.com", "/session"),
            ("github.com", "/sessions/two-factor"),
            ("github.com", "/sessions/verified-device"),
            ("github.com", "/login/device/code"),
        ] {
            assert!(
                m.interactive_hit(host, path).is_some(),
                "{host}{path} 应判定为需要人工处理"
            );
        }
        // 大小写不同的主机名仍是同一个站
        assert!(m.interactive_hit("GitHub.com", "/session").is_some());
        // 停在授权确认页上说明需要人工点「同意」
        assert!(m.on_consent_page("github.com", "/login/oauth/authorize?client_id=a"));
    }

    #[test]
    fn relogin_action_has_no_status_query() {
        // AgentRouter 是否提供独立状态查询尚未实测，没有回查能力就不能靠它兜底
        assert!(tpl().action.status_query().is_none());
    }

    #[test]
    fn click_action_exposes_its_status_query() {
        let t = SiteTemplate {
            action: Action::Click {
                page: "/console".into(),
                button_text: "签到".into(),
                action_api: "/api/checkin".into(),
                receipt_field: "checked_in".into(),
                status: StatusQuery {
                    api: "/api/checkin/status".into(),
                    done_field: "checked_in".into(),
                },
            },
            ..agentrouter_daily_login()
        };
        assert!(t.action.status_query().is_some());
        assert_eq!(Action::CONSENT_GRACE_SECS, 12);
    }
}
