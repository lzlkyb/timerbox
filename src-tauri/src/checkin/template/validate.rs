//! 模板校验：导航白名单、字段合法性，以及用户添加站点的规范化。
//!
//! 这一层是安全边界而不是表单校验。配置和站点探测的结果都是外部输入，
//! 任何一条都不允许借模板去扩大浏览器的可达范围。

use super::{Action, CUSTOM_PREFIX, LoginMethod, SiteTemplate, provider};
use url::Url;

impl SiteTemplate {
    /// 主框架导航白名单：`Ok` 表示模板声明过这个目标。
    ///
    /// 只认精确主机名，不认子域、通配或用户信息段，所以
    /// `agentrouter.org.evil.com`、`agentrouter.org@evil.com` 都过不了。
    /// 站点的备用域名按同样的口径各自放行：同 scheme、同端口、精确主机名。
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
        let entry_ok = self.origins().any(|o| same_origin(o, &parsed));
        if entry_ok || (scheme_ok && port_ok && host_ok) {
            Ok(())
        } else {
            Err(format!("导航目标不在模板声明的范围内: {}", redact(url)))
        }
    }

    /// 模板自身合法性。注册表里的模板都要过这一关（见 tests）。
    pub fn validate(&self) -> Result<(), String> {
        self.check_origin("模板 origin", &self.origin)?;
        for (i, alt) in self.alt_origins.iter().enumerate() {
            let parsed = self.check_origin("备用域名", alt)?;
            if same_origin(&self.origin, &parsed) {
                return Err(format!("备用域名与主入口重复: {alt}"));
            }
            if self.alt_origins[..i]
                .iter()
                .any(|o| same_origin(o, &parsed))
            {
                return Err(format!("备用域名重复: {alt}"));
            }
        }
        Ok(())
    }

    /// 一个入口 origin 的合法性：带主机名，不带用户信息段、路径与查询串。
    fn check_origin(&self, what: &str, value: &str) -> Result<Url, String> {
        let parsed = Url::parse(value).map_err(|_| format!("{what}不是合法 URL"))?;
        if parsed.host_str().is_none_or(|h| h.is_empty()) {
            return Err(format!("{what}缺少主机名"));
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(format!("{what}带用户信息段"));
        }
        if parsed.path() != "/" || parsed.query().is_some() || parsed.fragment().is_some() {
            return Err(format!("{what}只能包含协议、主机与端口"));
        }
        Ok(parsed)
    }

    /// 用户添加的站点模板：按内置目录规范化，再检查是否可用。
    ///
    /// 配置是外部输入（手改过、旧版本写出的、被别的程序动过），所以这里不信任
    /// 其中的任何一条规则：
    ///
    /// - 提供方规则只认内置目录：同名的换成目录里的版本，目录里没有的拒绝；
    /// - 导航白名单由站点入口与目录推出来，不采纳配置里写的；
    /// - 入口只认公网域名上的 https，接口只认站内相对路径。
    pub fn customized(self) -> Result<Self, String> {
        self.customized_with(true)
    }

    /// `strict` 为假只给端到端测试用：放行回环主机上的 http 入口（模拟站点），
    /// 其余规则一条不少。生产入口一律走 [`SiteTemplate::customized`]。
    pub(crate) fn customized_with(self, strict: bool) -> Result<Self, String> {
        let mut t = self;
        let mut methods = Vec::new();
        for m in &t.methods {
            if methods.iter().any(|x: &LoginMethod| x.id == m.id) {
                return Err(format!("登录方式重复: {}", m.id));
            }
            let mut known = provider(&m.id).ok_or_else(|| format!("不支持的登录方式: {}", m.id))?;
            // 用户添加的站点没有经过真实验收
            known.verified = false;
            methods.push(known);
        }
        t.methods = methods;
        t.hosts = derive_hosts(&t);
        t.check_custom(strict)?;
        Ok(t)
    }

    fn check_custom(&self, strict: bool) -> Result<(), String> {
        self.validate()?;
        if !self.id.starts_with(CUSTOM_PREFIX)
            || self.id.len() > 120
            || !self
                .id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || ":._-".contains(c))
        {
            return Err(format!("站点 id 必须形如 {CUSTOM_PREFIX}<域名>"));
        }
        if self.methods.is_empty() {
            return Err("站点至少要有一种登录方式".into());
        }
        for entry in self.origins() {
            let url = Url::parse(entry).map_err(|_| format!("站点入口不是合法地址: {entry}"))?;
            if crate::checkin::registry::candidates().iter().any(|s| {
                url.host_str().is_some_and(|host| {
                    let domain = s
                        .origin
                        .trim_start_matches("https://")
                        .trim_start_matches("www.");
                    let host = host.trim_end_matches('.');
                    host == domain
                        || host
                            .strip_suffix(domain)
                            .is_some_and(|prefix| prefix.ends_with('.'))
                })
            }) {
                return Err("该站点尚未验收，请使用本机签到提醒".into());
            }
            if !strict {
                continue;
            }
            if url.scheme() != "https" {
                return Err(format!("站点入口必须用 https: {entry}"));
            }
            if url.port().is_some() {
                return Err(format!("站点入口不能带端口: {entry}"));
            }
            if !is_public_host(url.host_str().unwrap_or_default()) {
                return Err(format!("站点入口必须是公网域名: {entry}"));
            }
        }
        for (what, path) in [
            ("登录页", &self.login_path),
            ("账号接口", &self.self_api),
            ("退出接口", &self.logout_api),
        ] {
            if !is_site_path(path) {
                return Err(format!("{what}必须是站内路径"));
            }
        }
        if !is_identifier(&self.identity_id) || !is_identifier(&self.identity_name) {
            return Err("账号字段名只能是字母、数字与下划线".into());
        }
        if self.logout_clear_keys.iter().any(|k| !is_identifier(k)) {
            return Err("退出时要清掉的键只能是字母、数字与下划线".into());
        }
        check_text(&self.label, 60)?;
        if let Some(b) = &self.balance
            && (!is_identifier(&b.field) || b.per_unit == 0 || b.per_unit > 1_000_000_000_000)
        {
            return Err("余额字段名只能是字母、数字与下划线，换算比例必须是正数".into());
        }
        for m in &self.methods {
            if !is_site_path(&m.callback_api) {
                return Err(format!("{} 的回调接口必须是站内路径", m.label));
            }
        }
        match &self.action {
            Action::Relogin {
                receipt_field,
                already_messages,
                receipt_text,
            } => {
                if !is_identifier(receipt_field) {
                    return Err("回执字段名只能是字母、数字与下划线".into());
                }
                for m in already_messages {
                    check_text(m, 60)?;
                }
                check_text(receipt_text, 120)?;
            }
            Action::Click {
                page,
                button_text,
                action_api,
                receipt_field,
                status,
            } => {
                if !is_site_path(page) || !is_site_path(action_api) || !is_site_path(&status.api) {
                    return Err("签到页与签到接口必须是站内路径".into());
                }
                check_text(button_text, 60)?;
                if !is_identifier(receipt_field) || !is_field_path(&status.done_field) {
                    return Err("回执字段名只能由字母、数字、下划线与点组成".into());
                }
            }
        }
        Ok(())
    }
}

/// 导航白名单：站点自己的入口主机 + 各登录提供方要求经过的主机。
///
/// 内置条目与用户添加的站点用同一份推导，免得两处规则对不上。
pub(crate) fn derive_hosts(t: &SiteTemplate) -> Vec<String> {
    let mut hosts: Vec<String> = t
        .origins()
        .filter_map(|o| {
            Url::parse(o)
                .ok()
                .and_then(|u| u.host_str().map(str::to_string))
        })
        .collect();
    for m in &t.methods {
        for h in m
            .interactive
            .iter()
            .map(|r| &r.host)
            .chain(m.consent.iter().map(|c| &c.host))
        {
            if !hosts.iter().any(|x| x == h) {
                hosts.push(h.clone());
            }
        }
    }
    hosts
}

/// `url` 与 `origin` 是否同源：scheme、主机、端口都相同（主机不分大小写）。
/// `origin` 不是合法 URL 时视为不同源。
fn same_origin(origin: &str, url: &Url) -> bool {
    Url::parse(origin).is_ok_and(|o| {
        o.scheme() == url.scheme()
            && o.port_or_known_default() == url.port_or_known_default()
            && o.host_str()
                .is_some_and(|h| h.eq_ignore_ascii_case(url.host_str().unwrap_or("")))
    })
}

/// 站内路径：以单个 `/` 开头，不带协议与主机（`//host`、`javascript:` 都不行），
/// 不含 `..`、空白与控制字符。这些路径会被拼在站点入口后面，由浏览器打开。
fn is_site_path(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 200
        && p.starts_with('/')
        && !p.starts_with("//")
        && !p.contains(':')
        && !p.split('/').any(|seg| seg == "..")
        && p.chars().all(|c| c.is_ascii_graphic())
}

/// 字段名或键名：字母、数字、下划线。
fn is_identifier(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// 嵌套字段路径，如 `stats.checked_in_today`：每段都是标识符，最多 4 层。
/// 够表达上游 `data.stats.*` 这类结构，又不至于让配置里写出一条任意深的链。
fn is_field_path(s: &str) -> bool {
    let segs: Vec<&str> = s.split('.').collect();
    s.len() <= 160 && !segs.is_empty() && segs.len() <= 4 && segs.iter().all(|p| is_identifier(p))
}

/// 会显示给用户或写进日志的文字：不能是空白，不能太长，不能带控制字符。
fn check_text(s: &str, max: usize) -> Result<(), String> {
    if s.trim().is_empty() || s.chars().count() > max || s.chars().any(char::is_control) {
        return Err("文字不能为空、过长或带控制字符".to_string());
    }
    Ok(())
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
