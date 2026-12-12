//! 站点适配器：按模板把「一次签到」拆成浏览器里的具体步骤，并把站点回执翻译成核验结论。
//!
//! 两种动作类型各一条流程，流程本身与具体站点无关 —— 站点的差异全在
//! [`SiteTemplate`] 的数据里。所以模拟站点与真实站点跑的是同一份代码，
//! 测试里覆盖到的分支在生产里同样成立。
//!
//! 提交时机的纪律：`before_submit` 在动作**发出之前**调用，由调用方把提交阶段落盘。
//! 之后发生的任何异常都归为 [`RunStep::Unknown`]（动作已发出、结果不明），
//! 而不是「失败，可以重来」。

use crate::checkin::browser::flow::{js_clear_keys, js_fetch, js_find_clickable};
use crate::checkin::browser::{Browser, Flow, LaunchOptions, TargetKind, main_page};
use crate::checkin::result::CheckinOutcome;
use crate::checkin::template::{Action, LoginMethod, SiteTemplate, StatusQuery};
use crate::config::SiteConnection;
use anyhow::{Result, bail};
use serde_json::Value;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// 打开页面的时限
const NAV_TIMEOUT: Duration = Duration::from_secs(30);
/// 页面内单次请求的时限
const API_TIMEOUT: Duration = Duration::from_secs(20);
/// 等操作按钮出现
const BUTTON_TIMEOUT: Duration = Duration::from_secs(20);
/// 点下登录之后等回执。要经过授权来源的一跳，给足余量。
const LOGIN_TIMEOUT: Duration = Duration::from_secs(90);
/// 点下签到按钮之后等回执
const ACTION_TIMEOUT: Duration = Duration::from_secs(45);
/// 站点返回的说明文字最多记这么多，避免把整页错误堆栈写进日志
const MAX_SITE_MESSAGE: usize = 120;

/// 一次执行的输入。全部来自任务与授权记录，适配器不自己去找配置。
pub struct RunInput<'a> {
    pub tpl: &'static SiteTemplate,
    pub conn: &'a SiteConnection,
    pub profile_dir: PathBuf,
    pub headless: bool,
}

/// 适配器交回的结果。
pub enum RunStep {
    /// 有明确结论。
    Done(CheckinOutcome),
    /// 动作已经发出，但没拿到回执。能不能回查由调用方决定。
    Unknown { detail: String },
}

/// 状态回查的结论。
pub enum StatusVerdict {
    CheckedIn {
        evidence: String,
    },
    NotCheckedIn,
    /// 回查不了。`auth_lost` 表示原因是登录失效（应暂停任务等重新授权）。
    Unavailable {
        detail: String,
        auth_lost: bool,
    },
}

/// 自动执行时沿用的浏览器标识（与首次绑定时一致）。
pub fn ua_of(conn: &SiteConnection) -> Option<(String, Option<Value>)> {
    (!conn.user_agent.is_empty()).then(|| (conn.user_agent.clone(), conn.ua_ch.clone()))
}

pub(crate) fn launch_options<'a>(input: &'a RunInput<'a>) -> LaunchOptions<'a> {
    LaunchOptions {
        profile_dir: &input.profile_dir,
        headless: input.headless,
        user_agent: (!input.conn.user_agent.is_empty()).then_some(input.conn.user_agent.as_str()),
    }
}

/// 执行一次签到。`before_submit` 在动作发出之前调用；它返回错误时不会提交。
pub fn run(input: &RunInput, before_submit: &mut dyn FnMut() -> Result<(), String>) -> RunStep {
    let mut browser = match Browser::open(&launch_options(input)) {
        Ok(b) => b,
        // 浏览器没起来 = 动作根本没发出，站点什么都没收到。这是本机的临时故障
        // （配置目录一时被占、浏览器正在更新），该重做，而不是记成「站点异常」
        // 就把这一天搁下 —— 那样一次偶发的启动失败等于当天不签到。
        Err(e) => {
            return RunStep::Done(CheckinOutcome::Retryable {
                detail: format!("无法启动浏览器: {e}"),
            });
        }
    };
    let step = match &input.tpl.action {
        Action::Relogin { .. } => relogin(&mut browser, input, before_submit),
        Action::Click { .. } => click_checkin(&mut browser, input, before_submit),
    };
    browser.close();
    step
}

/// 只读回查：当前登录态下今天的签到是否已经完成。
pub fn verify_status(browser: &mut Browser, input: &RunInput) -> StatusVerdict {
    let Action::Click { page, status, .. } = &input.tpl.action else {
        return StatusVerdict::Unavailable {
            detail: "该站点没有状态回查能力".into(),
            auth_lost: false,
        };
    };
    let mut flow = Flow::new(
        &mut browser.cdp,
        input.tpl,
        vec![input.tpl.self_api.clone(), status.api.clone()],
        ua_of(input.conn),
    );
    let main = match open_page(&mut flow, input, page) {
        Ok(s) => s,
        Err(e) => {
            return StatusVerdict::Unavailable {
                detail: format!("无法打开站点页面: {e}"),
                auth_lost: false,
            };
        }
    };
    if !probe_logged_in(&mut flow, &main, input) {
        return StatusVerdict::Unavailable {
            detail: "站点登录已失效".into(),
            auth_lost: true,
        };
    }
    match flow.eval(&main, &js_fetch("GET", &status.api), API_TIMEOUT) {
        Ok(v) if v["body"]["success"] == true => {
            if is_done(status, &v["body"]) {
                StatusVerdict::CheckedIn {
                    evidence: format!("回执丢失后状态回查：{}=true", status.done_field),
                }
            } else {
                StatusVerdict::NotCheckedIn
            }
        }
        Ok(v) => StatusVerdict::Unavailable {
            detail: format!("状态回查失败（HTTP {}）", v["status"]),
            auth_lost: false,
        },
        Err(e) => StatusVerdict::Unavailable {
            detail: format!("状态回查失败: {e}"),
            auth_lost: false,
        },
    }
}

/// 登录触发签到：退出站点会话 → 重新登录 → 读登录回调的响应。
fn relogin(
    browser: &mut Browser,
    input: &RunInput,
    before_submit: &mut dyn FnMut() -> Result<(), String>,
) -> RunStep {
    let Action::Relogin { .. } = &input.tpl.action else {
        return RunStep::Done(action_mismatch());
    };
    let Some(method) = input.tpl.method(&input.conn.login_method) else {
        return RunStep::Done(CheckinOutcome::SiteRejected {
            detail: format!(
                "模板 {} 不提供登录方式 {}",
                input.tpl.id, input.conn.login_method
            ),
        });
    };

    let mut flow = Flow::new(
        &mut browser.cdp,
        input.tpl,
        vec![method.callback_api.clone(), input.tpl.self_api.clone()],
        ua_of(input.conn),
    );
    let main = match open_page(&mut flow, input, &input.tpl.login_path) {
        Ok(s) => s,
        Err(e) => return pre_submit(e),
    };

    // 1) 仍是登录态：先走官网的退出动作。FAQ 写的是「退出后重新登录才会到账」，
    //    只在本地清掉会话而不通知站点，不算是官网意义上的退出。
    if probe_logged_in(&mut flow, &main, input) {
        let status = flow
            .eval(&main, &js_fetch("GET", &input.tpl.logout_api), API_TIMEOUT)
            .ok()
            .and_then(|v| v["status"].as_i64())
            .unwrap_or(0);
        // 4xx 也算退完了：会话本来就已经失效。请求没发出去或站点出错才需要重来。
        if status == 0 || status >= 500 {
            return RunStep::Done(CheckinOutcome::Retryable {
                detail: format!("站点退出未完成（HTTP {status}）"),
            });
        }
        let _ = flow.eval(
            &main,
            &js_clear_keys(&input.tpl.logout_clear_keys),
            API_TIMEOUT,
        );
        // 重新加载登录页：页面内存里还是登录态，登录表单未必渲染出来
        if let Err(e) = reload(&mut flow, &main, input) {
            return pre_submit(e);
        }
    }

    // 2) 等登录入口出现
    let point = match flow.locate(
        &main,
        &js_find_clickable(&method.button_text),
        BUTTON_TIMEOUT,
    ) {
        Ok(Some(p)) => p,
        Ok(None) => {
            return RunStep::Done(CheckinOutcome::SiteRejected {
                detail: format!("登录页上没有找到「{}」入口，站点可能已改版", method.label),
            });
        }
        Err(e) => return pre_submit(e),
    };

    // 3) 先登记提交阶段，再点下去
    if let Err(e) = before_submit() {
        return RunStep::Done(CheckinOutcome::Retryable {
            detail: format!("登记提交阶段失败: {e}"),
        });
    }
    // 点击之后「有没有事情发生」的基准：开过几个窗口、主页面提交过几次。
    // 必须在点下去**之前**取：发点击的那几条命令在等响应时就会把途中到达的
    // 事件交给流程处理，窗口和跳转的计数在 `click_at` 返回前可能已经变了。
    // 事后再取，基准里就混进了这次点击自己的效果，下面「什么都没发生」的判断
    // 会把「窗口开出来了但没回调」也判成可以重来 —— 等于再登录一次。
    let mark = (flow.popups_opened(), flow.commits(&main));
    // 登记已经落盘：点击没有完整发出时不能当成「没提交过」
    if let Err(e) = flow.click_at(&main, point) {
        return RunStep::Unknown {
            detail: format!("点击没有完整发出: {e}"),
        };
    }

    // 4) 等站点回执
    let grace = Duration::from_secs(Action::CONSENT_GRACE_SECS);
    flow.wait_until(Instant::now() + LOGIN_TIMEOUT, |f| {
        f.hit(&method.callback_api).is_some()
            || f.hit_failed(&method.callback_api)
            || f.obs().interactive.is_some()
            || f.obs().blocked.is_some()
            || f.obs().gone
            || f.consent_age().is_some_and(|a| a >= grace)
    });
    let step = settle_after_login(&mut flow, input, method, &main, mark);
    log::info!("重登流程结束: {}", flow.diagnostics());
    step
}

fn settle_after_login(
    flow: &mut Flow,
    input: &RunInput,
    method: &LoginMethod,
    main: &str,
    mark: (u32, u32),
) -> RunStep {
    if let Some(hit) = flow.hit(&method.callback_api).cloned() {
        let body = match flow.read_body(&hit) {
            Ok(b) => b,
            Err(e) => {
                return RunStep::Unknown {
                    detail: format!("站点回执读取失败: {e}"),
                };
            }
        };
        flow.close_popups();
        return RunStep::Done(receipt_to_outcome(classify_login_receipt(
            input.tpl,
            &body,
            Some(&input.conn.account_id),
        )));
    }
    if let Some(it) = flow.obs().interactive.clone() {
        // 提供方没有放行，站点那边没有发生登录 —— 这是确定的结论，不是「结果不明」
        return RunStep::Done(CheckinOutcome::NeedsAuth {
            reason: format!(
                "{} 要求登录或额外验证（{}{}）",
                method.label, it.host, it.path
            ),
        });
    }
    // 走到这里说明登录回调接口从未被调用：站点那边没有发生登录，结果并不「不明」。
    // 越界导航是确定性的（模板过期，或页面被篡改），记站点异常，不落定业务日。
    if let Some(b) = flow.obs().blocked.clone() {
        return RunStep::Done(CheckinOutcome::SiteRejected {
            detail: format!("登录过程中出现越界导航，已拦截: {b}"),
        });
    }
    if flow
        .consent_age()
        .is_some_and(|a| a >= Duration::from_secs(Action::CONSENT_GRACE_SECS))
    {
        return RunStep::Done(CheckinOutcome::NeedsAuth {
            reason: format!("{} 停在授权确认页，需要人工同意", method.label),
        });
    }
    if flow.hit_failed(&method.callback_api) {
        // 请求发出去了但没拿到响应：站点那边可能已经处理，结果不明
        return RunStep::Unknown {
            detail: "站点的登录回执请求失败（没有收到响应）".into(),
        };
    }
    if flow.obs().gone {
        return RunStep::Unknown {
            detail: "浏览器在返回回执前退出".into(),
        };
    }
    // 没开出登录窗口、主页面没跳转、回调接口也没被请求过：站点和授权来源
    // 都没收到任何东西，这次点击什么都没发生。常见原因是页面取 state 太慢，
    // 过了浏览器认定的「用户手势」有效期，窗口被弹窗拦截器拦下。
    // 这是可以安全重做的，不该标成「结果不明」而占住这一天。
    // 三个条件缺一不可：只要有一处动过，就回到下面保守的「结果不明」。
    if flow.popups_opened() == mark.0 && flow.commits(main) == mark.1 {
        return RunStep::Done(CheckinOutcome::Retryable {
            detail: format!(
                "点击「{}」之后没有打开登录窗口（可能被浏览器拦截），站点没有收到登录请求",
                method.label
            ),
        });
    }
    RunStep::Unknown {
        detail: format!("等待登录回执超时（{} 秒）", LOGIN_TIMEOUT.as_secs()),
    }
}

/// 独立签到动作：恢复会话 → 回查状态 → 点签到 → 读接口响应 → 再回查。
fn click_checkin(
    browser: &mut Browser,
    input: &RunInput,
    before_submit: &mut dyn FnMut() -> Result<(), String>,
) -> RunStep {
    let Action::Click {
        page,
        button_text,
        action_api,
        receipt_field,
        status,
    } = &input.tpl.action
    else {
        return RunStep::Done(action_mismatch());
    };

    let mut flow = Flow::new(
        &mut browser.cdp,
        input.tpl,
        vec![
            action_api.clone(),
            status.api.clone(),
            input.tpl.self_api.clone(),
        ],
        ua_of(input.conn),
    );
    let main = match open_page(&mut flow, input, page) {
        Ok(s) => s,
        Err(e) => return pre_submit(e),
    };

    // 1) 会话必须还有效
    if !probe_logged_in(&mut flow, &main, input) {
        return RunStep::Done(CheckinOutcome::NeedsAuth {
            reason: "站点登录已失效".into(),
        });
    }
    // 2) 已经签过就不再点。有回查能力的站点，「今天已签」是可以确定知道的。
    let current = flow.eval(&main, &js_fetch("GET", &status.api), API_TIMEOUT);
    if current.as_ref().is_ok_and(|v| is_done(status, &v["body"])) {
        return RunStep::Done(CheckinOutcome::AlreadyCheckedIn {
            evidence: format!("状态回查：{}=true", status.done_field),
        });
    }
    // 3) 等按钮 → 登记 → 点
    let point = match flow.locate(&main, &js_find_clickable(button_text), BUTTON_TIMEOUT) {
        Ok(Some(p)) => p,
        Ok(None) => {
            return RunStep::Done(CheckinOutcome::SiteRejected {
                detail: format!("页面上没有找到「{button_text}」按钮，站点可能已改版"),
            });
        }
        Err(e) => return pre_submit(e),
    };
    if let Err(e) = before_submit() {
        return RunStep::Done(CheckinOutcome::Retryable {
            detail: format!("登记提交阶段失败: {e}"),
        });
    }
    // 登记已经落盘：点击没有完整发出时不能当成「没提交过」
    if let Err(e) = flow.click_at(&main, point) {
        return RunStep::Unknown {
            detail: format!("点击没有完整发出: {e}"),
        };
    }
    // 4) 等接口响应
    flow.wait_until(Instant::now() + ACTION_TIMEOUT, |f| {
        f.hit(action_api).is_some()
            || f.hit_failed(action_api)
            || f.obs().blocked.is_some()
            || f.obs().gone
    });
    if let Some(hit) = flow.hit(action_api).cloned() {
        let body = match flow.read_body(&hit) {
            Ok(b) => b,
            Err(e) => {
                return RunStep::Unknown {
                    detail: format!("签到回执读取失败: {e}"),
                };
            }
        };
        if body["success"] != true {
            // 动作已经发出去了，站点给的是否定的回答：落定这一天，不再重复提交
            return RunStep::Done(CheckinOutcome::Refused {
                detail: format!("签到被站点拒绝：{}", site_message(&body["message"])),
            });
        }
        let claimed = body["data"][receipt_field.as_str()] == true;
        // 接口返回成功不等于额度到账：再回查一次，以状态为准。
        let after = flow.eval(&main, &js_fetch("GET", &status.api), API_TIMEOUT);
        if after.as_ref().is_ok_and(|v| is_done(status, &v["body"])) {
            return RunStep::Done(CheckinOutcome::CheckedIn {
                receipt: if claimed {
                    format!("{receipt_field}=true，状态回查一致")
                } else {
                    format!("接口返回成功，状态回查 {}=true", status.done_field)
                },
            });
        }
        if claimed {
            return RunStep::Done(CheckinOutcome::CheckedIn {
                receipt: format!("{receipt_field}=true（状态回查未确认）"),
            });
        }
        return RunStep::Done(CheckinOutcome::Unconfirmed {
            detail: "签到接口返回成功，但没有签到回执，状态回查也未确认".into(),
        });
    }
    // 同上：回调接口没被调用过，站点没有收到签到请求，这是确定性的站点异常。
    if let Some(b) = flow.obs().blocked.clone() {
        return RunStep::Done(CheckinOutcome::SiteRejected {
            detail: format!("签到过程中出现越界导航，已拦截: {b}"),
        });
    }
    if flow.hit_failed(action_api) {
        return RunStep::Unknown {
            detail: "站点的签到回执请求失败（没有收到响应）".into(),
        };
    }
    if flow.obs().gone {
        return RunStep::Unknown {
            detail: "浏览器在返回回执前退出".into(),
        };
    }
    RunStep::Unknown {
        detail: format!("等待签到回执超时（{} 秒）", ACTION_TIMEOUT.as_secs()),
    }
}

fn action_mismatch() -> CheckinOutcome {
    CheckinOutcome::SiteRejected {
        detail: "模板声明的动作类型与适配器不符".into(),
    }
}

fn pre_submit(e: anyhow::Error) -> RunStep {
    // 走到这里动作还没发出，站点那边什么都没发生，可以安全重做。
    RunStep::Done(CheckinOutcome::Retryable {
        detail: e.to_string(),
    })
}

fn open_page(flow: &mut Flow, input: &RunInput, path: &str) -> Result<String> {
    let (session, target) = main_page(flow.cdp)?;
    flow.attach(&session, &target, TargetKind::Main, false);
    let url = page_url(input, path);
    flow.navigate(&session, &url)?;
    flow.wait_ready(&session, NAV_TIMEOUT)?;
    if let Some(b) = flow.obs().blocked.clone() {
        bail!("页面被导航守卫拦截: {b}");
    }
    Ok(session)
}

fn reload(flow: &mut Flow, session: &str, input: &RunInput) -> Result<()> {
    // Page.navigate 只认完整地址：相对路径会被浏览器直接拒掉，而这条命令
    // 是只发不等的，页面停在原地没人知道，最后表现成「加载超时」。
    flow.navigate(session, &page_url(input, &input.tpl.login_path))?;
    flow.wait_ready(session, NAV_TIMEOUT)
}

fn page_url(input: &RunInput, path: &str) -> String {
    format!("{}{}", input.tpl.origin, path)
}

fn probe_logged_in(flow: &mut Flow, session: &str, input: &RunInput) -> bool {
    flow.eval(session, &js_fetch("GET", &input.tpl.self_api), API_TIMEOUT)
        .is_ok_and(|v| v["body"]["success"] == true)
}

fn is_done(status: &StatusQuery, body: &Value) -> bool {
    body["success"] == true && body["data"][status.done_field.as_str()] == true
}

fn site_message(v: &Value) -> String {
    let text = v.as_str().unwrap_or("站点没有给出原因");
    text.chars().take(MAX_SITE_MESSAGE).collect()
}

// ---------- 回执解读 ----------

/// 登录回调响应的解读结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Receipt {
    CheckedIn { receipt: String },
    AlreadyCheckedIn { evidence: String },
    Unconfirmed { detail: String },
    AccountMismatch { got: String, expected: String },
    Rejected { detail: String },
}

/// 解读登录回调接口的响应。
///
/// `expected_account` 是绑定时的站点账号标识；绑定时传 `None`（还没有绑定）。
pub fn classify_login_receipt(
    tpl: &SiteTemplate,
    body: &Value,
    expected_account: Option<&str>,
) -> Receipt {
    let Action::Relogin {
        receipt_field,
        already_messages,
        receipt_text,
        ..
    } = &tpl.action
    else {
        return Receipt::Rejected {
            detail: "模板不是登录触发签到".into(),
        };
    };
    if body["success"] != true {
        return Receipt::Rejected {
            detail: format!("站点拒绝了登录：{}", site_message(&body["message"])),
        };
    }
    // 官网前端把 message == "bind" 当作「绑定账号」而不是登录
    if body["message"] == "bind" {
        return Receipt::Rejected {
            detail: "站点返回的是绑定结果而不是登录".into(),
        };
    }
    let got = account_id_of(&body["data"], &tpl.identity_id);
    if let Some(expected) = expected_account
        && !got.is_empty()
        && got != expected
    {
        return Receipt::AccountMismatch {
            got,
            expected: expected.to_string(),
        };
    }
    if body["data"][receipt_field.as_str()] == true {
        return Receipt::CheckedIn {
            receipt: format!("{receipt_field}=true（官网提示：{receipt_text}）"),
        };
    }
    let message = body["message"].as_str().unwrap_or_default();
    if already_messages
        .iter()
        .any(|k| message.contains(k.as_str()))
    {
        return Receipt::AlreadyCheckedIn {
            evidence: format!("站点返回「{}」", site_message(&body["message"])),
        };
    }
    Receipt::Unconfirmed {
        detail: format!("站点只返回登录成功（{receipt_field} 不为 true），没有签到回执"),
    }
}

pub fn receipt_to_outcome(receipt: Receipt) -> CheckinOutcome {
    match receipt {
        Receipt::CheckedIn { receipt } => CheckinOutcome::CheckedIn { receipt },
        Receipt::AlreadyCheckedIn { evidence } => CheckinOutcome::AlreadyCheckedIn { evidence },
        Receipt::Unconfirmed { detail } => CheckinOutcome::Unconfirmed { detail },
        Receipt::AccountMismatch { got, expected } => CheckinOutcome::NeedsAuth {
            reason: format!("登录得到的账号（id {got}）与绑定账号（id {expected}）不一致"),
        },
        // 登录已经发出去了，站点给的是否定的回答：落定这一天，不再重复登录
        Receipt::Rejected { detail } => CheckinOutcome::Refused { detail },
    }
}

/// 站点用户对象里的账号标识：数字与字符串两种写法都接受。
fn account_id_of(data: &Value, field: &str) -> String {
    match &data[field] {
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.clone(),
        _ => String::new(),
    }
}

/// 登录完成后的站点账号：标识 + 脱敏标签。绑定时用它建立授权记录。
pub fn identity_of(tpl: &SiteTemplate, data: &Value) -> Option<(String, String)> {
    let id = account_id_of(data, &tpl.identity_id);
    if id.is_empty() {
        return None;
    }
    let raw = data[tpl.identity_name.as_str()]
        .as_str()
        .unwrap_or_default();
    Some((id, crate::config::mask_user(raw)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tpl() -> &'static SiteTemplate {
        crate::checkin::template::find("agentrouter.daily-login").unwrap()
    }

    /// 官网前端读取的字段形状：`{success, message, data}`，`data` 是用户对象。
    fn body(id: i64, checked_in: bool) -> Value {
        serde_json::json!({
            "success": true, "message": "",
            "data": { "id": id, "username": "someone", "display_name": "someone", "quota": 1,
                      "checked_in": checked_in }
        })
    }

    #[test]
    fn checked_in_true_is_a_checkin_receipt() {
        let r = classify_login_receipt(tpl(), &body(42, true), Some("42"));
        assert_eq!(
            r,
            Receipt::CheckedIn {
                receipt: "checked_in=true（官网提示：签到成功，新增额度已到账）".into()
            }
        );
        assert!(receipt_to_outcome(r).is_success());
    }

    /// 只登录成功、没有签到证据：记「待确认」，不能当成成功。
    #[test]
    fn plain_login_success_is_unconfirmed() {
        let r = classify_login_receipt(tpl(), &body(42, false), Some("42"));
        assert!(matches!(r, Receipt::Unconfirmed { .. }));
        assert!(!receipt_to_outcome(r).is_success());
    }

    /// 官网没有返回 checked_in 字段时同样只是登录成功。
    #[test]
    fn missing_receipt_field_is_unconfirmed() {
        let b = serde_json::json!({ "success": true, "message": "", "data": { "id": 42 } });
        assert!(matches!(
            classify_login_receipt(tpl(), &b, Some("42")),
            Receipt::Unconfirmed { .. }
        ));
    }

    /// 「站点明确已签到」只认模板声明过的关键字。AgentRouter 的模板没有声明，
    /// 所以任何 message 都不会被猜成已签到。
    #[test]
    fn already_checked_in_requires_a_declared_signal() {
        let b = serde_json::json!({
            "success": true, "message": "今日已签到", "data": { "id": 42, "checked_in": false }
        });
        assert!(matches!(
            classify_login_receipt(tpl(), &b, Some("42")),
            Receipt::Unconfirmed { .. }
        ));

        let mut with_signal = tpl().clone();
        let Action::Relogin {
            already_messages, ..
        } = &mut with_signal.action
        else {
            panic!("内置模板应是登录触发签到");
        };
        already_messages.push("已签到".into());
        assert_eq!(
            classify_login_receipt(&with_signal, &b, Some("42")),
            Receipt::AlreadyCheckedIn {
                evidence: "站点返回「今日已签到」".into()
            }
        );
    }

    #[test]
    fn login_as_a_different_account_needs_reauth() {
        let r = classify_login_receipt(tpl(), &body(43, true), Some("42"));
        let outcome = receipt_to_outcome(r);
        assert!(outcome.pauses_task(), "账号不一致必须暂停任务");
        assert!(!outcome.is_success(), "别的账号签到了不能算这个账号成功");
    }

    #[test]
    fn string_and_numeric_ids_compare_equal() {
        let b = serde_json::json!({ "success": true, "data": { "id": "42", "checked_in": true } });
        assert!(matches!(
            classify_login_receipt(tpl(), &b, Some("42")),
            Receipt::CheckedIn { .. }
        ));
    }

    #[test]
    fn site_rejection_and_bind_result_are_not_logins() {
        let rejected = serde_json::json!({ "success": false, "message": "state is invalid" });
        assert_eq!(
            classify_login_receipt(tpl(), &rejected, None),
            Receipt::Rejected {
                detail: "站点拒绝了登录：state is invalid".into()
            }
        );
        let bind = serde_json::json!({ "success": true, "message": "bind", "data": {} });
        assert!(matches!(
            classify_login_receipt(tpl(), &bind, None),
            Receipt::Rejected { .. }
        ));
    }

    /// 登录发出去了、站点回绝：这与提交之前的「站点异常」不是一回事 ——
    /// 必须落定业务日，否则下一个时间点会把同一次登录再发一遍。
    #[test]
    fn a_login_rejected_by_the_site_settles_the_day() {
        let rejected = serde_json::json!({ "success": false, "message": "state is invalid" });
        let outcome = receipt_to_outcome(classify_login_receipt(tpl(), &rejected, None));
        assert!(
            matches!(outcome, CheckinOutcome::Refused { .. }),
            "{outcome:?}"
        );
        assert!(outcome.settles_day(), "提交之后被拒要落定");
        assert!(!outcome.is_retryable(), "不能排回重试队列");
        assert!(outcome.is_failure(), "要让人知道");
    }

    #[test]
    fn identity_is_extracted_and_masked() {
        let (id, label) = identity_of(tpl(), &body(42, true)["data"]).unwrap();
        assert_eq!(id, "42");
        assert_eq!(label, "s***e", "展示名只能以脱敏形式保留");
        assert!(identity_of(tpl(), &serde_json::json!({})).is_none());
    }

    #[test]
    fn site_message_is_bounded() {
        let long = "x".repeat(1_000);
        assert_eq!(
            site_message(&Value::String(long)).chars().count(),
            MAX_SITE_MESSAGE
        );
    }
}
