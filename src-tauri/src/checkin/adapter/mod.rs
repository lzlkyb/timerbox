//! 站点适配器：按模板把「一次签到」拆成浏览器里的具体步骤，并把站点回执翻译成核验结论。
//!
//! 两种动作类型各一条流程，流程本身与具体站点无关 —— 站点的差异全在
//! [`SiteTemplate`] 的数据里。所以模拟站点与真实站点跑的是同一份代码，
//! 测试里覆盖到的分支在生产里同样成立。
//!
//! 提交时机的纪律：`before_submit` 在动作**发出之前**调用，由调用方把提交阶段落盘。
//! 之后发生的任何异常都归为 [`RunStep::Unknown`]（动作已发出、结果不明），
//! 而不是「失败，可以重来」。

use crate::checkin::browser::flow::{js_clear_keys, js_fetch, js_find_clickable, js_local_user};
use crate::checkin::browser::{Browser, Flow, LaunchOptions, TargetKind, main_page};
use crate::checkin::result::{Balance, BalanceReading, CheckinOutcome};
use crate::checkin::template::{Action, LoginMethod, SiteTemplate, StatusQuery};
use crate::config::SiteConnection;
use anyhow::{Result, bail};
use serde_json::Value;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[path = "到账核验.rs"]
mod audit;
pub(crate) use audit::binding_evidence;
mod click;
mod login;
mod probe;

use click::*;
use login::*;
pub use probe::*;

/// 打开页面的时限
const NAV_TIMEOUT: Duration = Duration::from_secs(30);

/// 页面内单次请求的时限
const API_TIMEOUT: Duration = Duration::from_secs(20);

/// 等操作按钮出现。
///
/// 生产保持宽裕：登录页常见是 SPA，`wait_ready` 只保证 `readyState` 到
/// interactive，登录按钮往往还要等一轮接口回来才渲染。给 20 秒是为了不把
/// 「慢」误判成「站点改版」—— 后者会让用户去手工重连一个其实没坏的站点。
///
/// 端到端不走这个值：模拟站点的页面是静态的，按钮第一帧就在，
/// 走满 20 秒纯粹是白等（见 [`RunInput::button_timeout`]）。
const BUTTON_TIMEOUT: Duration = Duration::from_secs(20);

/// 点下登录之后等回执。要经过授权来源的一跳，给足余量。
const LOGIN_TIMEOUT: Duration = Duration::from_secs(90);

/// 点下登录之后「彻底没动静」多久就判定窗口被浏览器拦了。
///
/// 浏览器只对「用户手势」有效期内的 `window.open` 放行（Chromium 约 5 秒）。
/// 过了这个时刻窗口不可能再打开，再等满 [`LOGIN_TIMEOUT`] 不会改变结论 ——
/// 只会让用户对着一个没反应的按钮干等一分半。留 3 秒余量覆盖慢网络下
/// 「点下去了，请求还在路上」的情形。
const LOGIN_NO_ACTIVITY_GRACE: Duration = Duration::from_secs(8);

/// 点下签到按钮之后等回执
const ACTION_TIMEOUT: Duration = Duration::from_secs(45);

/// 站点返回的说明文字最多记这么多，避免把整页错误堆栈写进日志
const MAX_SITE_MESSAGE: usize = 120;

/// 站点限流时的 HTTP 状态码。
const RATE_LIMITED: i64 = 429;

/// 适配器顺带读到的东西：不是核验结论，但要记进运行记录。
#[derive(Debug, Default)]
pub struct RunObs {
    /// 签到前后的站点额度
    pub balance: BalanceReading,
    /// 站点限流时要求至少隔多少秒再试
    pub retry_after: Option<i64>,
}

/// 一次执行的输入。全部来自任务与授权记录，适配器不自己去找配置。
pub struct RunInput<'a> {
    pub tpl: &'a SiteTemplate,
    pub conn: &'a SiteConnection,
    pub profile_dir: PathBuf,
    pub headless: bool,
    /// 等操作按钮出现的时限。`None` 用生产值 [`BUTTON_TIMEOUT`]。
    ///
    /// 只有端到端测试会传短值：模拟站点的按钮是静态 HTML，第一帧就在，
    /// 「按钮不存在」这种断言等满 20 秒没有任何额外信息。
    pub button_timeout: Option<Duration>,
}

impl RunInput<'_> {
    fn button_timeout(&self) -> Duration {
        self.button_timeout.unwrap_or(BUTTON_TIMEOUT)
    }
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

/// 按钮查找超时：端到端测试下收紧，生产返回 `None` 用 [`BUTTON_TIMEOUT`]。
///
/// 判定依据与 `no_proxy` 一致 —— 端到端有一条独立开关，生产永远走宽裕的那个值。
/// 收紧它的原因很直接：模拟站点的页面是静态 HTML，按钮第一帧就在，
/// 「按钮不存在」这条断言等满 20 秒拿不到任何额外信息，只是让门禁变慢。
pub(crate) fn e2e_button_timeout() -> Option<Duration> {
    crate::checkin::browser::browser_tests_enabled().then_some(Duration::from_secs(3))
}

pub(crate) fn launch_options<'a>(input: &'a RunInput<'a>) -> LaunchOptions<'a> {
    LaunchOptions {
        profile_dir: &input.profile_dir,
        headless: input.headless,
        user_agent: (!input.conn.user_agent.is_empty()).then_some(input.conn.user_agent.as_str()),
        // 端到端测试的模拟站点在回环上，不能被系统代理接管；生产照常走系统代理
        no_proxy: crate::checkin::browser::browser_tests_enabled(),
    }
}

/// 执行一次签到。`before_submit` 在动作发出之前调用；它返回错误时不会提交。
/// 顺带读到的余额与限流间隔写进 `obs`。
pub fn run(
    input: &RunInput,
    before_submit: &mut dyn FnMut() -> Result<(), String>,
    obs: &mut RunObs,
) -> RunStep {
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
        Action::Relogin { .. } => relogin(&mut browser, input, before_submit, obs),
        Action::Click { .. } => click_checkin(&mut browser, input, before_submit, obs),
    };
    let step = match step {
        RunStep::Unknown { detail } => {
            let outcome = if input.tpl.action.status_query().is_none() {
                CheckinOutcome::NeedsVerification {
                    detail: format!("{detail}；登录已经发出，本次不会重复提交，请到站点核对"),
                }
            } else {
                // 当前执行还持有同一个 profile 的浏览器。回查必须复用它；重新启动
                // Chromium 会把第二次启动转给已有实例后立即退出（通常是退出码 0），
                // 这会把真实的「回执丢失」误报成「浏览器启动失败」。
                let verdict = verify_status(&mut browser, input);
                unknown_after_status(detail, verdict)
            };
            RunStep::Done(outcome)
        }
        other => other,
    };
    browser.close();
    step
}

/// 只读试跑与回执恢复共用账号核对和状态解析，不经过签到动作或提交登记。
pub fn preview(input: &RunInput) -> Result<String, String> {
    if !input.tpl.agentrouter() && input.tpl.action.status_query().is_none() {
        return Err("登录触发型站点不支持只读查询".into());
    }
    let mut browser =
        Browser::open(&launch_options(input)).map_err(|_| "无法启动浏览器，请检查本机浏览器")?;
    let verdict = verify_status(&mut browser, input);
    browser.close();
    match verdict {
        StatusVerdict::CheckedIn { evidence } if input.tpl.agentrouter() => Ok(evidence),
        StatusVerdict::CheckedIn { .. } => Ok("今日已签到，未提交".into()),
        StatusVerdict::NotCheckedIn => Ok("今日尚未签到，未提交".into()),
        StatusVerdict::Unavailable { detail, .. } => Err(detail),
    }
}

/// 只读回查：当前登录态下今天的签到是否已经完成。
pub fn verify_status(browser: &mut Browser, input: &RunInput) -> StatusVerdict {
    if input.tpl.agentrouter() {
        return audit::preview(browser, input);
    }
    let Action::Click { status, .. } = &input.tpl.action else {
        return StatusVerdict::Unavailable {
            detail: "该站点没有状态回查能力".into(),
            auth_lost: false,
        };
    };
    match with_bound_session(browser, input, |flow, session| {
        flow.eval(session, &js_fetch("GET", &status.api), API_TIMEOUT)
            .ok()
            .and_then(|v| today_state(status, &v))
            .ok_or_else(|| "无法确认今日状态".into())
    }) {
        Ok(true) => StatusVerdict::CheckedIn {
            evidence: format!("回执丢失后状态回查：{}=true", status.done_field),
        },
        Ok(false) => StatusVerdict::NotCheckedIn,
        Err(detail) => StatusVerdict::Unavailable {
            auth_lost: detail.starts_with("登录已失效"),
            detail,
        },
    }
}

/// 把动作提交后的状态回查结论换算成签到结果。阴性或不可用时保留待核实，
/// 不能因为一次回查没有看到结果就再次提交。
pub(crate) fn unknown_after_status(detail: String, verdict: StatusVerdict) -> CheckinOutcome {
    match verdict {
        StatusVerdict::CheckedIn { evidence } => CheckinOutcome::CheckedIn { receipt: evidence },
        StatusVerdict::NotCheckedIn => CheckinOutcome::NeedsVerification {
            detail: format!("{detail}；尚未查到今日签到，请到站点核对"),
        },
        StatusVerdict::Unavailable {
            detail: d,
            auth_lost: true,
        } => CheckinOutcome::NeedsAuth {
            reason: format!("站点登录已失效（{d}）"),
        },
        StatusVerdict::Unavailable { detail: d, .. } => CheckinOutcome::NeedsVerification {
            detail: format!("{detail}；回查失败：{d}"),
        },
    }
}

/// 打开页面并等它可用，交给后面的步骤。页面地址用绑定时选定的入口。
///
/// 凭据导出（`cloud::creds`）也走这里，所以是 `pub(crate)`：它需要与签到执行
/// 完全相同的那几步 —— 同一个入口、同一套导航守卫、同样的「加载完再动手」。
pub(crate) fn open_page(flow: &mut Flow, input: &RunInput, path: &str) -> Result<String> {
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

/// 打开模板声明的签到页，确认会话登录的仍是绑定时的那个账号，再把页面交给 `use_it`。
///
/// **只读**：不开弹窗、不点任何东西、不向站点提交。凭据导出用它 —— 没确认会话
/// 属于谁之前，不把任何东西交出去。登录态读的是模板的 `self_api`，与签到执行
/// 判「会话还有效」是同一个接口、同一套判断（[`probe_self`]）。
pub(crate) fn with_bound_session<T>(
    browser: &mut Browser,
    input: &RunInput,
    use_it: impl FnOnce(&mut Flow, &str) -> Result<T, String>,
) -> Result<T, String> {
    let Action::Click { page, status, .. } = &input.tpl.action else {
        return Err("该站点没有状态回查能力，无法确认会话".into());
    };
    let mut flow = Flow::new(
        &mut browser.cdp,
        input.tpl,
        vec![input.tpl.self_api.clone(), status.api.clone()],
        ua_of(input.conn),
    );
    let session =
        open_page(&mut flow, input, page).map_err(|e| format!("无法打开站点页面: {e}"))?;
    let expired = "登录已失效，请先重新连接站点账号";
    match probe_self(&mut flow, &session, input) {
        SelfProbe::LoggedIn(data) | SelfProbe::LoggedInLocal(data) => {
            let got = account_id_of(&data, &input.tpl.identity_id);
            if got.is_empty() || got != input.conn.account_id {
                // 会话还有效，但登录的换了个人：同样不能当成绑定账号的会话交出去
                return Err(format!("{expired}（当前登录的不是绑定的那个账号）"));
            }
        }
        SelfProbe::LoggedOut => return Err(expired.into()),
        // 读不出结论（限流、站点出错）不等于没登录：说清楚是哪一步没成，别误导去重新授权
        SelfProbe::Unsure(why) => return Err(format!("读取站点登录态失败（{why}），请稍后再试")),
    }
    use_it(&mut flow, &session)
}

#[cfg(test)]
mod tests;
