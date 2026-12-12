//! 站点探测：填一个网址，只读地认出它是什么程序、能怎么签到。
//!
//! 中转站大多是同一几个开源程序搭的（New API 一族）。这类站点的 `/api/status`
//! 不用登录就公开站点名称、版本号、开了哪些登录方式、有没有独立签到接口。
//! 所以接一个新站点不必手写模板：探测一遍，按程序类型生成草稿，由用户确认。
//!
//! 探测**只发不带凭据的 GET**：不带 cookie、不登录、不点任何东西，也不跟随
//! 重定向。站点地址必须是公网域名上的 https —— 用户填的是外部输入，
//! 不能借它让应用去连本机或内网的服务。
//!
//! 探测出来的只是「站点自报的家门」，不是验收：生成的模板里登录方式一律标为
//! 未验证，能不能真的签到要靠真实账号跑过才知道。

use crate::checkin::template::{self, Action, CUSTOM_PREFIX, SiteTemplate, StatusQuery};
use crate::checkin::unsupported;
use serde::Serialize;
use serde_json::Value;
use std::io::Read;
use std::time::Duration;
use url::Url;

mod http;
pub mod newapi;

use http::*;
use newapi::{classify_checkin, read_status};

/// 单个请求的超时：站点再慢，也不该让人对着「识别中」等太久。
const TIMEOUT: Duration = Duration::from_secs(10);

/// 响应上限：状态接口正常只有几 KB，超出说明这不是预期的接口。
const MAX_BODY: u64 = 256 * 1024;

/// 探测时报的身份：不伪装成浏览器，站点侧看得出这是本应用的只读探测。
const USER_AGENT: &str = concat!("TimerBox/", env!("CARGO_PKG_VERSION"), " (site probe)");

/// 「请求根本没到达站点」的两句话。它们同时是换出口重试的判据，所以定成
/// 常量：文案改一处就够了，不会出现「改了提示、回退失效」这种暗坑。
const MSG_TIMEOUT: &str = "连接站点超时，请确认这个地址能访问";

const MSG_UNREACHABLE: &str = "连不上站点，请确认这个地址能访问";

/// 这条失败是不是「压根没连上」。站点已经给了答复（不认识、没开签到、
/// 跳转到别处）就不该再换个代理试一遍 —— 换出口也是同一句话。
fn is_unreachable(err: &str) -> bool {
    err == MSG_TIMEOUT || err == MSG_UNREACHABLE
}

/// 探测结果，连同按它生成的站点模板草稿。
#[derive(Debug, Clone, Serialize)]
pub struct ProbeReport {
    /// 规范后的站点入口
    pub origin: String,
    /// 程序类型，如 `new-api`
    pub kind: &'static str,
    /// 站点自报的名称
    pub label: String,
    /// 站点自报的版本
    pub version: Option<String>,
    /// 内置目录里的每一种登录方式，带「这个站点开没开」
    pub login_methods: Vec<LoginOffer>,
    pub checkin: CheckinKind,
    /// 额度换算：多少额度单位等于 1 美元
    pub quota_per_unit: Option<u64>,
    /// 探测中发现的、添加之前应该知道的事
    pub notes: Vec<String>,
    /// 按探测结果生成的模板草稿。用户确认后原样交给 `add_checkin_site`，
    /// 由后端再校验一遍。
    pub template: SiteTemplate,
}

#[derive(Debug, Clone, Serialize)]
pub struct LoginOffer {
    pub id: String,
    pub label: String,
    pub enabled: bool,
}

/// 这个站点能怎么签到。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CheckinKind {
    /// 页面上有独立的签到按钮，而且可以回查状态
    Independent,
    /// 退出后重新登录即签到，没有独立的状态查询
    OnLogin,
    /// 这个站点没有可用的签到
    None,
}

/// 探测一个网址。正式入口：只认公网域名上的 https。
///
/// 出网方式见 [`super::net`]：先按 reqwest 的默认方式发，真连不上且有系统
/// 代理时换代理重试一次。浏览器能打开、这里报「连不上」的那种割裂，就是
/// 靠这一步补上的。
pub fn probe(url: &str) -> Result<ProbeReport, String> {
    let direct = build_client(None)?;
    let first = match probe_with(&direct, url, true) {
        Ok(report) => return Ok(report),
        Err(e) => e,
    };
    if !is_unreachable(&first) {
        return Err(first);
    }
    let Some(proxy) = super::net::system_proxy() else {
        return Err(format!(
            "{first}。这台机器没有配置系统代理；如果浏览器能打开这个地址，说明它走的是浏览器自己的代理，本工具读不到。"
        ));
    };
    let via = build_client(Some(&proxy))?;
    probe_with(&via, url, true).map_err(|e| {
        if is_unreachable(&e) {
            format!("{e}。已经试过系统代理 {proxy}，仍然连不上")
        } else {
            e
        }
    })
}

fn build_client(proxy: Option<&str>) -> Result<reqwest::blocking::Client, String> {
    let mut builder = reqwest::blocking::Client::builder()
        .timeout(TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(USER_AGENT);
    // 不给 proxy 时保持 reqwest 的默认行为（读环境变量），不要顺手 no_proxy，
    // 否则本来靠环境变量的机器会被这层改动打断。
    if let Some(addr) = proxy {
        builder = builder
            .proxy(reqwest::Proxy::all(addr).map_err(|e| format!("系统代理 {addr} 不可用: {e}"))?);
    }
    builder
        .build()
        .map_err(|e| format!("初始化探测客户端失败: {e}"))
}

/// `strict` 为假时放宽「必须是公网域名上的 https」：只给端到端测试探测
/// 回环上的模拟站点用。
pub(crate) fn probe_with(
    client: &reqwest::blocking::Client,
    url: &str,
    strict: bool,
) -> Result<ProbeReport, String> {
    let origin = normalize_origin(url, strict)?;
    let host = Url::parse(&origin)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default();

    // 先判「签到只在 App 里」：这类站点没有可探测的接口，发请求既要白跑一趟，
    // 也可能让站点的风控记下一笔。文案要说清「在哪」与「为什么做不到」。
    if let Some(info) = unsupported::app_only(&host) {
        return Err(unsupported::explain(info));
    }

    let (_, status) = get_json(client, &origin, newapi::STATUS_API)?;
    let facts = read_status(&status).ok_or_else(|| {
        // 有些站把非浏览器请求挡在外面，回的是反爬挑战页而不是 JSON。它们可能
        // 就在内置清单里 —— 把人指到列表里那一条，比一句「认不出」有用得多。
        if let Some(tpl) = super::registry::all()
            .iter()
            .find(|t| t.hosts.iter().any(|h| h.eq_ignore_ascii_case(&host)))
        {
            return format!(
                "{host} 是内置站点「{}」，但自动识别没通过（接口没给出可读的应答，可能是开了反爬，也可能是一时异常）。不用粘地址，直接在站点列表里选它就行。",
                tpl.label
            );
        }
        format!(
            "认不出 {host} 是什么站点。目前能自动识别的是 New API / One API 搭的中转站（AI 服务平台）；论坛、PT 站等其它类型还没有接入。"
        )
    })?;

    let offers: Vec<LoginOffer> = template::provider_ids()
        .into_iter()
        .map(|id| LoginOffer {
            label: template::provider(id).map(|m| m.label).unwrap_or_default(),
            id: id.to_string(),
            enabled: facts.oauth.contains(&id),
        })
        .collect();
    if !offers.iter().any(|o| o.enabled) {
        return Err(format!(
            "{} 没有开通 GitHub 或 Linux DO 登录，暂时接不了（目前只支持这两种）",
            facts.label
        ));
    }

    // 独立签到有没有：直接问接口比看开关准 —— 各分支版本的字段有出入。
    // 但先得排掉一种假信号：全站登录守卫会让任何 /api/user/* 都回 401，
    // 所以签到接口要登录、账号接口不要，才算这个接口真的存在。
    let route = get_json(client, &origin, newapi::CHECKIN_API).ok();
    let asks_login = matches!(route.as_ref(), Some((401 | 403, _)));
    let self_route = if asks_login {
        get_json(client, &origin, newapi::SELF_API).ok()
    } else {
        None
    };
    let guarded = asks_login && matches!(self_route.as_ref(), Some((401 | 403, _)));
    let checkin = classify_checkin(facts.checkin_enabled, route.as_ref(), guarded);
    let mut notes = Vec::new();
    if guarded && checkin == CheckinKind::OnLogin {
        notes.push(
            "这个站点对未登录的请求一律回 401（连账号接口也这样），所以查不出有没有独立的签到按钮，按「重新登录即签到」处理；如果你在站点里能看到一个每天点的签到按钮，说明它另有入口。"
                .into(),
        );
    }
    let action = match checkin {
        CheckinKind::Independent => Action::Click {
            page: newapi::CHECKIN_PAGE.into(),
            button_text: newapi::CHECKIN_BUTTON.into(),
            action_api: newapi::CHECKIN_API.into(),
            receipt_field: newapi::RECEIPT_FIELD.into(),
            status: StatusQuery {
                api: newapi::CHECKIN_API.into(),
                done_field: newapi::DONE_FIELD.into(),
            },
        },
        CheckinKind::OnLogin => {
            // 守卫场景上面已经解释过一遍，不再重复同一件事
            if !guarded {
                notes.push(
                    "没有查到独立的签到接口，按「退出后重新登录即签到」处理；这个站点是否真的这样签到还没有实测。"
                        .into(),
                );
            }
            Action::Relogin {
                receipt_field: newapi::RECEIPT_FIELD.into(),
                already_messages: Vec::new(),
                receipt_text: "签到成功".into(),
            }
        }
        CheckinKind::None => {
            return Err(format!(
                "{} 没有开启签到功能，添加了也没有可签的东西",
                facts.label
            ));
        }
    };
    if facts.turnstile {
        notes.push(
            "这个站点开着人机验证：签到接口要求验证码时会暂停任务并通知你，需要你到站点手动处理。"
                .into(),
        );
    }
    // 已内置的站点不要再添加一份：重复的 id 会让同一个站点在列表里出现两次
    if let Some(builtin) = template::all()
        .iter()
        .find(|t| t.origins().any(|o| o == origin.as_str()))
    {
        notes.push(format!(
            "这个站点已内置为「{}」，直接在站点列表里选它就行，不用再添加一份。",
            builtin.label
        ));
    }

    let mut hosts = vec![host.clone()];
    for id in facts.oauth {
        if let Some(m) = template::provider(id) {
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
    }
    let template = SiteTemplate {
        id: format!("{CUSTOM_PREFIX}{host}"),
        version: 1,
        label: facts.label.clone(),
        origin: origin.clone(),
        alt_origins: Vec::new(),
        hosts,
        login_path: newapi::LOGIN_PATH.into(),
        self_api: newapi::SELF_API.into(),
        identity_id: "id".into(),
        identity_name: "display_name".into(),
        logout_api: newapi::LOGOUT_API.into(),
        // 上游前端的登录态放在 localStorage 里，分支之间键名不完全一致；
        // 常见的两个都清掉，清不存在的键没有副作用
        logout_clear_keys: vec!["user".into(), "token".into()],
        action,
        methods: offers
            .iter()
            .filter(|o| o.enabled)
            .filter_map(|o| template::provider(&o.id))
            .collect(),
        // 余额跟着状态接口给的换算比例走；没给就按这一族的默认值
        balance: Some(template::BalanceSpec {
            field: "quota".into(),
            per_unit: facts.quota_per_unit.unwrap_or(500_000),
        }),
    };
    Ok(ProbeReport {
        kind: newapi::KIND,
        label: facts.label,
        version: facts.version,
        login_methods: offers,
        checkin,
        quota_per_unit: facts.quota_per_unit,
        notes,
        origin,
        template,
    })
}

#[cfg(test)]
mod tests;
