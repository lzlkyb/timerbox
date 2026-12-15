//! 站点模板：一个站点怎么签到、允许导航到哪些域、成功证据是什么。
//!
//! 模板是数据而不是代码分支。适配器只有两种动作类型（见 [`Action`]），接新站点
//! 优先加数据；站点的步骤、授权要求和成功判据都在这里版本化。
//!
//! 模板有三个来源：
//!
//! - **内置**的（[`all`]）：随应用发布的站点条目（`assets/sites/*.json`），由
//!   [`crate::checkin::registry`] 按协议展开成模板；
//! - **用户添加**的（[`resolve`] 从配置里取）：由站点探测（`checkin::probe`）
//!   按程序类型生成、用户确认后保存。配置是外部输入，所以这些模板每次取用都要
//!   过 [`SiteTemplate::customized`]：提供方规则只认内置目录（[`provider`]），
//!   导航白名单由站点入口与目录推出来，不采纳配置里写的；
//! - **测试**用的临时登记（只在 `cfg(test)` 下存在）。
//!
//! 站点改版时先更新模板并升 `version`，运行记录里会带上当时的版本号，
//! 这样「哪一版模板在哪个站点跑出过什么结果」可以逐条对上。

use serde::{Deserialize, Serialize};

mod provider;
mod validate;

#[cfg(test)]
mod tests;

pub use provider::{provider, provider_ids};
pub(crate) use validate::derive_hosts;
pub use validate::{is_private_literal, is_public_host, redact};

pub use crate::checkin::registry::{all, custom, find, resolve};

#[cfg(test)]
pub(crate) use crate::checkin::test_registry;

/// 适配器协议版本。与模板版本分开记：模板改字段不必动适配器，
/// 适配器改流程也不必动每个模板。
pub const ADAPTER_VERSION: &str = "browser-v2";

/// 用户添加的站点模板的 id 前缀。带前缀是为了不可能与内置模板重名。
pub const CUSTOM_PREFIX: &str = "custom:";

/// 站点额度的读法：登录态接口的用户对象里哪个字段是余额、多少单位等于 1 美元。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BalanceSpec {
    /// 用户对象里的余额字段
    pub field: String,
    /// 站点的 `quota_per_unit`：这么多额度单位等于 1 美元
    pub per_unit: u64,
}

/// 模板的健康度：这个站点的签到方式现在还对不对。
///
/// 与 [`LoginMethod::verified`] 不是一回事：那个说的是「这种登录方式在本机跑通过」，
/// 这个说的是「整条签到路径最近还成立」。两者都只由实测记录推进，
/// 不因为「看起来没问题」而置为已验。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SiteStatus {
    /// 本机连续两个签到周期拿到过回执
    Verified,
    /// 有模板但还没有本机实测记录
    #[default]
    Pending,
    /// 超过一个维护周期没有成功过
    Stale,
    /// 连续失败到需要人工确认站点是否改版
    Broken,
}

impl SiteStatus {
    /// 界面上的文字。状态只有这四个，用户能一眼看懂。
    pub fn label(self) -> &'static str {
        match self {
            Self::Verified => "已验证",
            Self::Pending => "待验证",
            Self::Stale => "可能已失效",
            Self::Broken => "已失效",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteTemplate {
    /// 稳定标识，如 `agentrouter.daily-login`。任务与运行记录按它索引。
    pub id: String,
    pub version: u32,
    /// 展示名
    pub label: String,
    /// 站点的主入口 origin（scheme + 主机 + 端口）。
    ///
    /// 同时是登录提供方白名单的口径：白名单主机必须使用与它相同的 scheme 和端口，
    /// 所以 `https://agentrouter.org:8443` 与 `http://agentrouter.org` 都会被拒绝。
    pub origin: String,
    /// 与主入口等价的备用入口：同一站点的其它域名（站点公告里的「备用域名」）。
    ///
    /// 每一项都是完整的 origin，各自按自己的 scheme、主机、端口放行导航。绑定
    /// 时用哪一个入口由用户选定并记在授权记录上；登记与去重按模板 id，换域名
    /// 不会被当成另一个站点。
    pub alt_origins: Vec<String>,
    /// 允许主框架导航到达的主机（精确匹配，不支持通配与子域）：
    /// 各登录提供方的授信域。站点自己的入口由 `origin` 与 `alt_origins` 声明。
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
    /// 余额怎么读。不声明就不记余额。
    #[serde(default)]
    pub balance: Option<BalanceSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusQuery {
    /// 只读状态接口，返回 `{success, data}`
    pub api: String,
    /// `data[field] === true` 表示当日已签到
    pub done_field: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InteractiveRule {
    pub host: String,
    /// 路径精确匹配，或以 `/` 结尾时按前缀匹配
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
pub fn path_matches(path: &str, pattern: &str) -> bool {
    if pattern.ends_with('/') {
        path.starts_with(pattern)
    } else {
        path == pattern
    }
}

impl SiteTemplate {
    pub fn agentrouter(&self) -> bool {
        self.id == "agentrouter.daily-login" || (cfg!(test) && self.id == "mock.agentrouter")
    }

    pub fn assisted(&self) -> bool {
        self.id == "jianzhile.assisted"
    }

    pub fn local_trial(&self) -> bool {
        self.reminder_id().is_some()
    }

    pub fn reminder_id(&self) -> Option<&'static str> {
        match self.id.as_str() {
            "seekai.daily-checkin" => Some("seekai"),
            "jianzhile.assisted" => Some("jianzhile"),
            _ => None,
        }
    }

    pub fn method(&self, id: &str) -> Option<&LoginMethod> {
        self.methods.iter().find(|m| m.id == id)
    }

    /// 模板声明的全部站点入口：主入口在前。
    pub fn origins(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.origin.as_str()).chain(self.alt_origins.iter().map(String::as_str))
    }

    /// 用户选的入口是否在模板声明之内；空值表示用主入口。
    pub fn entry_for<'t>(&'t self, chosen: &str) -> Option<&'t str> {
        self.origins().find(|o| chosen.is_empty() || *o == chosen)
    }

    /// 这次实际使用的站点入口：授权记录上选定的那个。它已不在模板声明之内
    /// （模板更新后撤掉了这个域名）时退回主入口，而不是带着会话去一个
    /// 不再被声明的地方。
    pub fn origin_for<'t>(&'t self, chosen: &str) -> &'t str {
        self.entry_for(chosen).unwrap_or(self.origin.as_str())
    }
}
