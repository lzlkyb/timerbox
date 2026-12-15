//! 站点注册表：把「站点条目」按协议展开成可执行的模板。
//!
//! 加一个同协议的站点，过去要写几十行 Rust 结构体并重新发版；现在只需在
//! `assets/sites/*.json` 里加一条。站点的差异是数据，协议的行为是代码：
//!
//! ```text
//! assets/sites/newapi.json  ──按协议补字段──▶  SiteTemplate
//!   （id / origin / 登录方式 / 动作）           （适配器直接消费）
//! ```
//!
//! 三源合并的顺序是「内置 → 用户配置」，同 id 时用户配置优先（用户在
//! `custom:` 命名空间里，实际上不会与内置重名）。远程订阅清单留到后续阶段，
//! 这一层已经按同样的方式组织，接进来只多一个来源。
//!
//! 这里对内置条目的态度和对用户站点一样：字段不合法就不进注册表，只留日志。
//! 一个手改坏的 JSON 不该让整个应用起不来。

use crate::checkin::template::{
    self, Action, BalanceSpec, CUSTOM_PREFIX, SiteStatus, SiteTemplate,
};
use crate::config::AppConfig;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;

/// 随应用内嵌的站点清单。新增一份协议就加一行。
const BUILTIN_SOURCES: &[&str] = &[include_str!("../../assets/sites/newapi.json")];

/// 仅可人工处理的条目不能被自定义模板或备用入口提升为自动执行。
#[derive(Deserialize)]
pub struct Candidate {
    pub id: String,
    pub label: String,
    pub origin: String,
}

pub fn candidates() -> &'static [Candidate] {
    static SITES: OnceLock<Vec<Candidate>> = OnceLock::new();
    SITES.get_or_init(|| {
        serde_json::from_str(include_str!("../../assets/sites/签到候选.json"))
            .expect("内置签到候选清单格式错误")
    })
}

pub fn candidate(id: &str) -> Option<&'static Candidate> {
    candidates().iter().find(|s| s.id == id)
}

/// 一个内置站点的模板与它的健康度。
struct BuiltinSite {
    tpl: SiteTemplate,
    status: SiteStatus,
    verified_at: Option<String>,
}

struct Registry {
    templates: Vec<SiteTemplate>,
    /// 只对内置条目有记录；用户添加的站点一律「待验证」。
    meta: HashMap<String, SiteMeta>,
}

/// 界面上要展示的健康度。与模板分开存，免得这份记录混进配置。
#[derive(Debug, Clone, Serialize)]
pub struct SiteMeta {
    pub status: SiteStatus,
    pub verified_at: Option<String>,
}

/// 列表命令的返回形状：模板字段原样铺开，再带健康度。
#[derive(Debug, Clone, Serialize)]
pub struct SiteTemplateView {
    #[serde(flatten)]
    pub template: SiteTemplate,
    pub status: SiteStatus,
    pub verified_at: Option<String>,
}

// ---- 清单文件的结构 -------------------------------------------------------

#[derive(Debug, Deserialize)]
struct SiteFile {
    /// 这一份文件里的站点默认用哪个协议
    protocol: String,
    sites: Vec<SiteEntry>,
}

#[derive(Debug, Deserialize)]
struct SiteEntry {
    id: String,
    label: String,
    origin: String,
    #[serde(default)]
    version: Option<u32>,
    /// 覆盖文件级协议（同一份文件里放多种协议的站点时用）
    #[serde(default)]
    protocol: Option<String>,
    #[serde(default)]
    alt_origins: Vec<String>,
    #[serde(default)]
    methods: Vec<String>,
    action: ActionSpec,
    #[serde(default)]
    balance: Option<BalanceSpec>,
    #[serde(default)]
    status: SiteStatus,
    #[serde(default)]
    verified_at: Option<String>,
}

/// 清单里的动作写法比 [`Action`] 扁平一点：状态查询的两个字段拆开写，
/// 免得数据文件里出现三层嵌套。展开时再合成 `StatusQuery`。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
enum ActionSpec {
    Relogin {
        receipt_field: String,
        #[serde(default)]
        already_messages: Vec<String>,
        receipt_text: String,
    },
    Click {
        page: String,
        button_text: String,
        action_api: String,
        receipt_field: String,
        status_api: String,
        status_field: String,
    },
}

/// 一种协议的固定行为。站点条目只说「我是谁」，协议说「怎么签」。
struct Protocol {
    login_path: &'static str,
    self_api: &'static str,
    identity_id: &'static str,
    identity_name: &'static str,
    logout_api: &'static str,
    logout_clear_keys: &'static [&'static str],
}

/// 已支持的协议。认不出的协议一律拒绝：宁可不加载，也不猜。
fn protocol(id: &str) -> Option<Protocol> {
    match id {
        "newapi.v1" => Some(Protocol {
            login_path: "/login",
            self_api: "/api/user/self",
            identity_id: "id",
            identity_name: "display_name",
            logout_api: "/api/user/logout",
            // 上游前端的登录态放在 localStorage 里，分支之间键名不完全一致；
            // 常见的两个都清掉，清不存在的键没有副作用
            logout_clear_keys: &["user", "token"],
        }),
        _ => None,
    }
}

// ---- 加载与展开 -----------------------------------------------------------

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(load)
}

fn load() -> Registry {
    let mut out = Registry {
        templates: Vec::new(),
        meta: HashMap::new(),
    };
    for source in BUILTIN_SOURCES {
        for site in parse(source) {
            out.meta.insert(
                site.tpl.id.clone(),
                SiteMeta {
                    status: site.status,
                    verified_at: site.verified_at,
                },
            );
            out.templates.push(site.tpl);
        }
    }
    out
}

/// 解析一份清单。坏条目跳过并留日志，好条目照常进注册表。
fn parse(source: &str) -> Vec<BuiltinSite> {
    let file: SiteFile = match serde_json::from_str(source) {
        Ok(f) => f,
        Err(e) => {
            log::error!("站点清单解析失败，本次不加载任何内置站点: {e}");
            return Vec::new();
        }
    };
    let mut out = Vec::new();
    for entry in file.sites {
        match expand(&entry, &file.protocol) {
            Ok(site) => out.push(site),
            Err(e) => log::error!("忽略不合法的内置站点 {}: {e}", entry.id),
        }
    }
    out
}

/// 测试用：解析一份清单，只返回展开成功的模板（不写全局注册表）。
#[cfg(test)]
pub(crate) fn parse_for_test(source: &str) -> Vec<SiteTemplate> {
    parse(source).into_iter().map(|s| s.tpl).collect()
}

fn expand(entry: &SiteEntry, file_protocol: &str) -> Result<BuiltinSite, String> {
    let proto_id = entry.protocol.as_deref().unwrap_or(file_protocol);
    let proto = protocol(proto_id).ok_or_else(|| format!("不认识的协议 {proto_id}"))?;

    if entry.id.starts_with(CUSTOM_PREFIX) {
        return Err(format!("内置站点不能用 {CUSTOM_PREFIX} 前缀"));
    }
    if entry.id.is_empty()
        || entry.id.len() > 120
        || !entry
            .id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || ".-_".contains(c))
    {
        return Err("站点 id 只能是小写字母、数字、点、横线与下划线".into());
    }

    let methods: Vec<_> = entry
        .methods
        .iter()
        .map(|id| {
            // 站内登录由用户在站点完成，只通过连续读取账号状态确认，不增加第三方跳转。
            if id == "site"
                && matches!(
                    entry.id.as_str(),
                    "seekai.daily-checkin" | "agentrouter.daily-login"
                )
            {
                return Ok(template::LoginMethod {
                    id: id.clone(),
                    label: "站内登录".into(),
                    button_text: String::new(),
                    callback_api: String::new(),
                    interactive: vec![],
                    consent: None,
                    verified: false,
                });
            }
            template::provider(id).ok_or_else(|| format!("登录提供方目录里没有 {id}"))
        })
        .collect::<Result<_, _>>()?;
    if methods.is_empty() {
        return Err("站点至少要声明一种登录方式".into());
    }

    let mut tpl = SiteTemplate {
        id: entry.id.clone(),
        version: entry.version.unwrap_or(1),
        label: entry.label.clone(),
        origin: entry.origin.clone(),
        alt_origins: entry.alt_origins.clone(),
        hosts: Vec::new(),
        login_path: proto.login_path.into(),
        self_api: proto.self_api.into(),
        identity_id: proto.identity_id.into(),
        identity_name: proto.identity_name.into(),
        logout_api: proto.logout_api.into(),
        logout_clear_keys: proto
            .logout_clear_keys
            .iter()
            .map(|s| s.to_string())
            .collect(),
        action: entry.action.to_action(),
        methods,
        balance: entry.balance.clone(),
    };
    tpl.hosts = template::derive_hosts(&tpl);

    tpl.validate()?;
    for origin in tpl.origins() {
        let url = url::Url::parse(origin).map_err(|_| format!("入口不是合法地址: {origin}"))?;
        if url.scheme() != "https" || url.port().is_some() {
            return Err(format!("内置站点的入口必须是 https 且不带端口: {origin}"));
        }
        if !template::is_public_host(url.host_str().unwrap_or_default()) {
            return Err(format!("内置站点的入口必须是公网域名: {origin}"));
        }
    }

    Ok(BuiltinSite {
        tpl,
        status: entry.status,
        verified_at: entry.verified_at.clone(),
    })
}

impl ActionSpec {
    fn to_action(&self) -> Action {
        match self {
            Self::Relogin {
                receipt_field,
                already_messages,
                receipt_text,
            } => Action::Relogin {
                receipt_field: receipt_field.clone(),
                already_messages: already_messages.clone(),
                receipt_text: receipt_text.clone(),
            },
            Self::Click {
                page,
                button_text,
                action_api,
                receipt_field,
                status_api,
                status_field,
            } => Action::Click {
                page: page.clone(),
                button_text: button_text.clone(),
                action_api: action_api.clone(),
                receipt_field: receipt_field.clone(),
                status: template::StatusQuery {
                    api: status_api.clone(),
                    done_field: status_field.clone(),
                },
            },
        }
    }
}

// ---- 对外接口（与改造前同名同签名）----------------------------------------

/// 内置模板注册表。
pub fn all() -> &'static [SiteTemplate] {
    &registry().templates
}

pub fn find(id: &str) -> Option<&'static SiteTemplate> {
    all().iter().find(|t| t.id == id).or({
        // 测试专用：模拟站点的模板只存在于测试代码里，由端到端测试临时登记。
        // 生产二进制里没有这个入口，模板只能来自内置列表。
        #[cfg(test)]
        {
            crate::checkin::test_registry::find(id)
        }
        #[cfg(not(test))]
        {
            None
        }
    })
}

/// 内置条目声明的健康度。用户添加的站点没有这一项（一律待验证）。
pub fn meta(id: &str) -> Option<&'static SiteMeta> {
    registry().meta.get(id)
}

/// 配置里合法的用户站点模板，已经按内置目录规范化。
///
/// 不合法的不返回（引用它的任务会显示「找不到签到模板」）：配置是外部输入，
/// 一个手改坏的模板不该让整个应用读不出配置。
pub fn custom(cfg: &AppConfig) -> Vec<SiteTemplate> {
    cfg.site_templates
        .iter()
        .filter_map(|t| match t.clone().customized() {
            Ok(t) => Some(t),
            Err(e) => {
                log::warn!("忽略不合法的站点模板 {}: {e}", t.id);
                None
            }
        })
        .collect()
}

/// 按 id 解析模板：内置的优先，其次是用户添加的站点（在配置里）。
pub fn resolve(cfg: &AppConfig, id: &str) -> Option<SiteTemplate> {
    find(id)
        .cloned()
        .or_else(|| custom(cfg).into_iter().find(|t| t.id == id))
}

/// 模板列表：内置在前，用户添加的在后，每条都带上健康度。
pub fn views(cfg: &AppConfig) -> Vec<SiteTemplateView> {
    let builtin = all().iter().map(|t| {
        let m = meta(&t.id);
        SiteTemplateView {
            template: t.clone(),
            status: m.map(|m| m.status).unwrap_or_default(),
            verified_at: m.and_then(|m| m.verified_at.clone()),
        }
    });
    let user = custom(cfg).into_iter().map(|t| SiteTemplateView {
        template: t,
        status: SiteStatus::Pending,
        verified_at: None,
    });
    builtin.chain(user).collect()
}
