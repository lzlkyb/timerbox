//! 首次绑定与重新授权：由用户在应用管理的专用浏览器窗口里完成站点登录。
//!
//! 应用不接触用户的站点密码，也不代替用户点「同意」：验证码、MFA、授权确认
//! 都由人在窗口里完成。应用只做三件事 ——
//!
//! 1. 用隔离的配置目录打开有头浏览器，并守住导航范围；
//! 2. 等登录回调接口出现成功的响应，从中取站点账号；
//! 3. 关闭浏览器（把会话写回配置目录），交出授权记录。
//!
//! 首次登录本身可能领取当天的额度（官网 FAQ：退出后重新登录才会到账），所以
//! 回调里的 `checked_in` 作为一次回执一并返回，由调用方写入运行记录与登记。
//!
//! 这一层**没有**「自动点登录」的代码路径。端到端测试通过 [`BindOptions::on_ready`]
//! 注入一个「扮演用户」的回调来点按钮，生产传 `None`。

use crate::checkin::adapter::{classify_login_receipt, identity_of, receipt_to_outcome};
use crate::checkin::browser::flow::{js_clear_keys, js_fetch, js_user_agent};
use crate::checkin::browser::{Browser, Flow, LaunchOptions, TargetKind, main_page};
use crate::checkin::result::CheckinOutcome;
use crate::checkin::template::{LoginMethod, SiteTemplate};
use crate::config::SiteConnection;
use anyhow::Result;
use serde_json::Value;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// 等用户完成授权的时限。生产用这个值：够慢慢填验证码、掏手机扫码。
///
/// 端到端测试**不能**用它——见 [`BindOptions::timeout`]。
pub const BIND_TIMEOUT: Duration = Duration::from_secs(600);
/// 登录态探测的间隔：从 [`PROBE_MIN`] 起，没探测到登录态就逐次加倍，到 [`PROBE_MAX`] 封顶。
/// 页面发生跳转时不等间隔、立刻探测。
const PROBE_MIN: Duration = Duration::from_secs(2);
const PROBE_MAX: Duration = Duration::from_secs(12);
/// 打开站点页面的时限
const NAV_TIMEOUT: Duration = Duration::from_secs(30);

/// 登录页就绪后的回调，拿到驱动页面的句柄。只有端到端测试会提供：
/// 它扮演「在窗口里点登录按钮的人」。生产传 `None`。
pub type LoginActor<'a> = Box<dyn FnMut(&mut Flow<'_>, &str) + 'a>;

pub struct BindOptions<'a> {
    pub tpl: &'a SiteTemplate,
    /// 这次打开的站点入口：模板声明的等价域名之一（主入口或备用域名）。
    /// 空值用主入口。
    pub origin: String,
    pub profile_dir: &'a Path,
    /// 用户在界面上选的登录方式。回调没被捕获时用它作为兜底。
    pub method_id: String,
    /// 重新授权：必须登录成同一个账号。
    pub reauth_for: Option<&'a SiteConnection>,
    pub cancel: &'a AtomicBool,
    /// 等登录完成的时限。
    ///
    /// 必须由调用方给，而不是像以前那样固定读 [`BIND_TIMEOUT`]：生产要的是
    /// 「给人留足十分钟」，自动化测试等十分钟就是灾难——一个假站点的小毛病能把
    /// CI 拖成一个小时。生产传 `BIND_TIMEOUT`，端到端测试传几十秒。
    pub timeout: Duration,
    /// 生产环境一律 false：绑定需要用户在窗口里操作。
    /// 只有端到端测试会置 true，让模拟站点自动放行、全程无人值守地跑完。
    pub headless: bool,
    /// 登录页就绪后调用一次，拿到驱动页面的句柄（会话 id）。
    ///
    /// **生产一律传 `None`**：站点登录由用户在窗口里完成，应用不代替用户操作。
    /// 端到端测试用它扮演「点击登录按钮的人」。
    pub on_ready: Option<LoginActor<'a>>,
    /// 浏览器不走系统代理。生产 false；端到端测试 true，理由见 `LaunchOptions::no_proxy`。
    pub no_proxy: bool,
}

pub struct BindSuccess {
    pub login_method: String,
    pub account_id: String,
    /// 脱敏的账号标签
    pub account_label: String,
    pub user_agent: String,
    pub ua_ch: Option<Value>,
    /// 绑定这次登录的回执
    pub receipt: CheckinOutcome,
    /// 授权回调是否被直接捕获。false 表示只通过登录态探测确认，没有签到回执。
    pub captured: bool,
}

pub fn bind(opts: &mut BindOptions) -> Result<BindSuccess, String> {
    let Some(selected) = opts.tpl.method(&opts.method_id) else {
        return Err(format!(
            "{} 不提供「{}」登录方式",
            opts.tpl.label, opts.method_id
        ));
    };
    let mut browser = Browser::open(&LaunchOptions {
        profile_dir: opts.profile_dir,
        headless: opts.headless,
        user_agent: None,
        no_proxy: opts.no_proxy,
    })
    .map_err(|e| format!("无法启动浏览器: {e}"))?;
    let result = drive(&mut browser, opts, selected);
    browser.close();
    result
}

fn drive(
    browser: &mut Browser,
    opts: &mut BindOptions,
    selected: &LoginMethod,
) -> Result<BindSuccess, String> {
    let tpl = opts.tpl;
    let entry = tpl.origin_for(&opts.origin).to_string();
    let mut interest: Vec<String> = tpl
        .methods
        .iter()
        .filter(|m| !m.callback_api.is_empty())
        .map(|m| m.callback_api.clone())
        .collect();
    interest.push(tpl.self_api.clone());
    let mut flow = Flow::new(&mut browser.cdp, tpl, interest, None);
    let (session, target) = main_page(flow.cdp).map_err(|e| e.to_string())?;
    flow.attach(&session, &target, TargetKind::Main, false);

    open_login_page(&mut flow, &session, &entry, &tpl.login_path)?;

    // 重新授权：先退出站点会话，保证接下来是一次全新的登录。
    // 提供方的会话如果还有效，这一步之后登录会直接放行；过期了就由用户重新验证。
    // 退出必须在站点页面上发：停在空白页时相对地址的请求发不出去，等于没退出。
    if opts.reauth_for.is_some() {
        let _ = flow.eval(
            &session,
            &js_fetch("GET", &tpl.logout_api),
            Duration::from_secs(20),
        );
        let _ = flow.eval(
            &session,
            &js_clear_keys(&tpl.logout_clear_keys),
            Duration::from_secs(10),
        );
        // 重新加载登录页：页面内存里还是登录态，登录表单未必渲染出来
        open_login_page(&mut flow, &session, &entry, &tpl.login_path)?;
    }
    if opts.cancel.load(Ordering::SeqCst) {
        return Err("已取消".into());
    }
    if let Some(actor) = opts.on_ready.as_mut() {
        actor(&mut flow, &session);
    }

    let deadline = Instant::now() + opts.timeout;
    let mut handled = 0usize;
    let mut probe_at = Instant::now();
    // 页面一跳转就探测一次（登录成功通常伴随跳转），平时按退避的节奏来：
    // 固定每 2 秒一次的话，用户慢慢填验证码的十分钟里要向站点打三百来次请求。
    let mut probe_every = PROBE_MIN;
    let mut last_commit = flow.commits(&session);
    let mut logged_streak = 0u32;
    loop {
        if opts.cancel.load(Ordering::SeqCst) {
            return Err("已取消".into());
        }
        flow.poll(Duration::from_millis(200));

        // 1) 登录回调：任何一种登录方式的回调接口返回成功即算完成
        while handled < flow.obs().hits.len() {
            let hit = flow.obs().hits[handled].clone();
            handled += 1;
            // 试用站点等浏览器回到站内，再同时确认账号和签到状态。仅有登录回调不足以开通。
            if tpl.local_trial() {
                continue;
            }
            let Some(method) = tpl.methods.iter().find(|m| m.callback_api == hit.api) else {
                continue;
            };
            let Ok(body) = flow.read_body(&hit) else {
                continue;
            };
            if hit.status != 200 || body["success"] != true || body["message"] == "bind" {
                continue;
            }
            let Some((account_id, account_label)) = identity_of(tpl, &body["data"]) else {
                continue;
            };
            check_same_account(opts, &account_id)?;
            let (user_agent, ua_ch) = read_user_agent(&mut flow, &session);
            // 回执先算出来：account_id 马上要被移进 BindSuccess
            let receipt = if tpl.agentrouter() {
                crate::checkin::adapter::binding_evidence(&mut flow, &session, &account_id)
            } else if tpl.action.status_query().is_some() {
                CheckinOutcome::Unconfirmed {
                    detail: "已绑定账号，尚未执行独立签到".into(),
                }
            } else {
                receipt_to_outcome(classify_login_receipt(tpl, &body, Some(&account_id)))
            };
            flow.close_popups();
            return Ok(BindSuccess {
                login_method: method.id.clone(),
                account_id,
                account_label,
                user_agent,
                ua_ch,
                receipt,
                captured: true,
            });
        }

        // 2) 没捕获到回调但已经登录（比如用了用户名密码）。连续几次探测都是
        //    登录态才采信，避免和进行中的授权流程抢结论。
        let commit = flow.commits(&session);
        let navigated = commit != last_commit;
        last_commit = commit;
        if navigated || Instant::now() >= probe_at {
            probe_at = Instant::now() + probe_every;
            let logged = flow
                .eval(
                    &session,
                    &js_fetch("GET", &tpl.self_api),
                    Duration::from_secs(20),
                )
                .is_ok_and(|v| v["status"] == 200 && v["body"]["success"] == true);
            logged_streak = if logged { logged_streak + 1 } else { 0 };
            // 还没登录：拉长间隔，别在用户填验证码的时候一直打扰站点。
            // 一探测到登录态就改回密集探测 —— 「连续三次」的确认不该让人多等。
            probe_every = if logged {
                PROBE_MIN
            } else {
                (probe_every * 2).min(PROBE_MAX)
            };
            if logged_streak >= 3 {
                let v = flow
                    .eval(
                        &session,
                        &js_fetch("GET", &tpl.self_api),
                        Duration::from_secs(20),
                    )
                    .map_err(|e| format!("读取站点账号失败: {e}"))?;
                if v["status"] != 200 || v["body"]["success"] != true {
                    return Err("无法确认当前站点登录状态".into());
                }
                let Some((account_id, account_label)) = identity_of(tpl, &v["body"]["data"]) else {
                    return Err("站点没有返回可识别的账号".into());
                };
                check_same_account(opts, &account_id)?;
                if tpl.local_trial() {
                    let status = tpl.action.status_query().ok_or("该站点缺少状态查询")?;
                    let response = flow
                        .eval(
                            &session,
                            &js_fetch("GET", &status.api),
                            Duration::from_secs(20),
                        )
                        .map_err(|_| "无法查询今日签到状态，未绑定")?;
                    crate::checkin::adapter::today_state(status, &response)
                        .ok_or("未取得有效的今日签到状态，暂时无法绑定。可继续使用本机提醒。")?;
                }
                let (user_agent, ua_ch) = read_user_agent(&mut flow, &session);
                let receipt = if tpl.agentrouter() {
                    crate::checkin::adapter::binding_evidence(&mut flow, &session, &account_id)
                } else {
                    CheckinOutcome::Unconfirmed {
                        detail: "未捕获到授权回调，只确认了站点已登录".into(),
                    }
                };
                return Ok(BindSuccess {
                    login_method: selected.id.clone(),
                    account_id,
                    account_label,
                    user_agent,
                    ua_ch,
                    receipt,
                    captured: false,
                });
            }
        }

        if flow.obs().gone {
            if std::env::var_os("TIMERBOX_BIND_TRACE").is_some() {
                let o = flow.obs();
                let hits: Vec<&str> = o.hits.iter().map(|h| h.api.as_str()).collect();
                eprintln!(
                    "[bind-trace] gone 时：nav={:?} nav_failed={:?} hits={:?} blocked={:?}",
                    o.nav, o.nav_failed, hits, o.blocked
                );
            }
            return Err("授权窗口已关闭，还没有完成站点登录".into());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "等待授权超时（{} 秒），请重新绑定",
                opts.timeout.as_secs()
            ));
        }
    }
}

fn open_login_page(
    flow: &mut Flow,
    session: &str,
    entry: &str,
    login_path: &str,
) -> Result<(), String> {
    flow.navigate(session, &format!("{}{}", entry, login_path))
        .map_err(|e| format!("打不开站点登录页: {e}"))?;
    flow.wait_ready(session, NAV_TIMEOUT)
        .map_err(|e| format!("站点登录页没有加载完成: {e}"))
}

fn check_same_account(opts: &BindOptions, account_id: &str) -> Result<(), String> {
    match opts.reauth_for {
        Some(prev) if prev.account_id != account_id => Err(format!(
            "登录的账号（id {account_id}）与原来绑定的账号（id {}）不一致",
            prev.account_id
        )),
        _ => Ok(()),
    }
}

fn read_user_agent(flow: &mut Flow, session: &str) -> (String, Option<Value>) {
    flow.eval(session, js_user_agent(), Duration::from_secs(5))
        .map(|v| {
            (
                v["ua"].as_str().unwrap_or_default().to_string(),
                v["ch"].as_object().map(|m| Value::Object(m.clone())),
            )
        })
        .unwrap_or_default()
}
