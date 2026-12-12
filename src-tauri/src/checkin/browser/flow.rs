//! 页面流程：在一个浏览器里驱动标签页，同时守住导航范围、捕获接口回执。
//!
//! 「自动执行」与「首次绑定」共用这个底座：
//! - **导航守卫**：主框架只能去模板声明的站点与授权域。请求在发出**之前**拦截
//!   （CDP `Fetch` 域），越界请求不会离开浏览器；页面跳转后再核对一次作为兜底。
//! - **回执捕获**：按接口前缀记录响应，适配器据此读取站点回执。走网络层而不是
//!   读界面上的提示文字：提示几秒就消失、还会随语言变。
//! - **弹窗**：登录按钮普遍用 `window.open` 新开窗口。新目标一律先暂停、
//!   布好守卫再放行，否则授权来源的第一个请求会在没人看管的情况下发出去。
//!
//! ## 事件必须随时被处理
//!
//! 被守卫拦下的文档请求会一直停着，直到有人回 `Fetch.continueRequest`。等待期间
//! 页面主线程是卡住的：任何要它应答的命令（`Page.getFrameTree`、`Runtime.evaluate`）
//! 都不会有回音。所以这里有一条硬规矩 ——
//!
//! > **等待任何命令的响应时，到达的事件照样立刻处理。**
//!
//! 事件处理函数因此只用「发出不等」的命令，不会在等待里再套一层等待。把事件
//! 排进队列、等当前命令返回再处理是不行的：实测那样每条命令都要卡满超时，
//! 页面加载被拖到 35 秒以上。
//!
//! 两个实测结论也写在这里，免得以后被「优化」回去：
//! - 自动接管新目标必须设在**浏览器级**。设在页面会话上只会把当前页自己报上来
//!   一条 `attachedToTarget`（这条不能当成新弹窗重新接管），而 `window.open` 开出的
//!   新窗口是浏览器的新目标，页面会话根本收不到 —— 窗口开了也没人知道；
//! - 刚开出的窗口停着等放行时，页面主线程不应答 `Page.getFrameTree`。主框架 id
//!   从第一次提交的事件里学到，接管时不问。

use crate::checkin::browser::cdp::{Cdp, Event};
use crate::checkin::template::{self, SiteTemplate};
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};
use url::Url;

/// 导航轨迹的保留条数：只用于诊断。
const NAV_TRACE: usize = 40;
/// 浏览器内部与无网络请求的地址，不参与白名单判断。
const NON_NETWORK_SCHEMES: [&str; 7] = [
    "about:",
    "data:",
    "blob:",
    "chrome:",
    "chrome-error:",
    "edge:",
    "devtools:",
];

/// 一条被关注的接口请求的结局。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiHit {
    pub session: String,
    pub request_id: String,
    /// 命中的接口前缀
    pub api: String,
    pub status: i64,
    /// 请求在网络层失败或被拦截，没有响应可读
    pub failed: bool,
}

/// 登录提供方在这一步要求人工介入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interactive {
    pub method: String,
    pub host: String,
    pub path: String,
}

/// 流程运行至今观察到的事实，供适配器判定结果。
#[derive(Debug, Default)]
pub struct Obs {
    /// 已完成的受关注请求，按完成顺序
    pub hits: Vec<ApiHit>,
    pub interactive: Option<Interactive>,
    /// 被拦截的导航（已脱敏）及原因
    pub blocked: Option<String>,
    /// 主框架导航轨迹（已脱敏），只用于诊断
    pub nav: Vec<String>,
    /// 主框架这次要打开的文档加载失败（已脱敏的地址与原因）
    pub nav_failed: Option<String>,
    /// 浏览器连接已断开（通常是浏览器被关闭或自行退出）
    pub gone: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetKind {
    Main,
    Popup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Click {
    Clicked,
    NotFound,
}

/// 元素中心点（CSS 像素，相对视口）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

struct Session {
    target_id: String,
    kind: TargetKind,
    /// 主框架 id；第一次提交之前还不知道
    frame_id: Option<String>,
    /// 主框架当前地址
    url: String,
    /// 子框架 id：它们的文档请求不按站点白名单拦截
    subframes: HashSet<String>,
    /// 进行中的受关注请求：requestId -> （命中的接口前缀，状态码；还没响应时为 0）
    pending: HashMap<String, (String, i64)>,
    /// 进行中的主框架文档请求：requestId -> 脱敏地址
    docs: HashMap<String, String>,
    /// 主框架的导航提交次数
    commits: u32,
    /// navigate 之后要等到的提交次数：旧文档此时还是「已加载」，不能当成新页面
    wait_commit: Option<u32>,
    /// 停在授权确认页上的起始时刻
    consent_since: Option<Instant>,
}

/// 与 CDP 连接无关的流程状态。单独成结构体是为了能和连接**分开借用**：
/// 等命令响应期间要用它处理事件，同时还得往连接里发命令。
struct FlowState {
    tpl: &'static SiteTemplate,
    /// 需要捕获响应的接口路径前缀
    interest: Vec<String>,
    /// 与绑定时一致的 UA（及 Client Hints）
    ua: Option<(String, Option<Value>)>,
    sessions: HashMap<String, Session>,
    obs: Obs,
    /// 流程中接管过的新窗口数。登录按钮靠 `window.open` 开窗，
    /// 这个数没变就说明窗口压根没开出来。
    popups: u32,
}

pub struct Flow<'a> {
    pub cdp: &'a mut Cdp,
    st: FlowState,
}

fn path_of(url: &str) -> String {
    Url::parse(url)
        .map(|u| u.path().to_string())
        .unwrap_or_default()
}

fn is_non_network(url: &str) -> bool {
    NON_NETWORK_SCHEMES.iter().any(|s| url.starts_with(s))
}

/// 请求路径命受了哪个受关注的接口：取**最长**的那条，且必须在路径段边界上。
///
/// 独立签到类站点的状态查询接口往往以签到接口为前缀
/// （`/api/checkin/status` 对 `/api/checkin`）。只按「谁先出现在表里」来认，
/// 提交前的那次状态查询就会被当成签到回执。
fn api_of<'a>(interest: &'a [String], path: &str) -> Option<&'a str> {
    interest
        .iter()
        .map(String::as_str)
        .filter(|p| {
            path == *p
                || path
                    .strip_prefix(p)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
        .max_by_key(|p| p.len())
}

impl<'a> Flow<'a> {
    pub fn new(
        cdp: &'a mut Cdp,
        tpl: &'static SiteTemplate,
        interest: Vec<String>,
        ua: Option<(String, Option<Value>)>,
    ) -> Self {
        Self {
            cdp,
            st: FlowState {
                tpl,
                interest,
                ua,
                sessions: HashMap::new(),
                obs: Obs::default(),
                popups: 0,
            },
        }
    }

    pub fn obs(&self) -> &Obs {
        &self.st.obs
    }

    /// 接管一个标签页：布好守卫与回执捕获。`resume` 用于刚被暂停的新目标。
    ///
    /// 全部是「发出不等」的命令。同一会话上的命令按发送顺序执行，所以最后一行
    /// 的「放行」一定排在 `Fetch.enable` 之后 —— 新窗口的第一个请求一定有人守。
    pub fn attach(&mut self, session: &str, target_id: &str, kind: TargetKind, resume: bool) {
        if self.st.sessions.is_empty() {
            // 浏览器级的自动接管：页面用 window.open 开出的新窗口是**浏览器**的新目标，
            // 不是这个页面的子目标。设在页面会话上只会报出页面自己，新窗口开了也没人知道
            // （实测如此）。waitForDebuggerOnStart 让新窗口在发出第一个请求之前先停住。
            self.cdp.send(
                None,
                "Target.setAutoAttach",
                json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true }),
            );
        }
        self.st.attach(self.cdp, session, target_id, kind, resume);
    }

    pub fn main_session(&self) -> Option<String> {
        self.st.main_session()
    }

    pub fn session_url(&self, session: &str) -> String {
        self.st.session_url(session)
    }

    /// 处理一条事件。没有事件时最多等 `timeout`；连接断开时记为 gone。
    pub fn poll(&mut self, timeout: Duration) -> bool {
        let Some(ev) = self.cdp.poll(timeout) else {
            if self.cdp.is_closed() {
                self.st.obs.gone = true;
            }
            return false;
        };
        let st = &mut self.st;
        st.handle(self.cdp, ev);
        true
    }

    /// 发命令并等它的响应。等待期间到达的事件照样处理（见模块说明）。
    fn call(
        &mut self,
        session: Option<&str>,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        let st = &mut self.st;
        let cdp: &mut Cdp = self.cdp;
        cdp.call_with(session, method, params, timeout, &mut |cdp, ev| {
            st.handle(cdp, ev)
        })
    }

    /// 反复处理事件直到条件成立或到达期限。
    pub fn wait_until(
        &mut self,
        deadline: Instant,
        mut cond: impl FnMut(&Flow<'a>) -> bool,
    ) -> bool {
        loop {
            if cond(self) {
                return true;
            }
            if self.st.obs.gone {
                return false;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return cond(self);
            }
            self.poll(left.min(Duration::from_millis(500)));
        }
    }

    /// 流程至今开出了几个新窗口（登录弹窗）。
    pub fn popups_opened(&self) -> u32 {
        self.st.popups
    }

    /// 某个页面主框架的导航提交次数。调用方在动作前后各取一次，比较得知
    /// 这个页面在动作之后有没有跳转。
    pub fn commits(&self, session: &str) -> u32 {
        self.st.sessions.get(session).map_or(0, |s| s.commits)
    }

    /// 停在授权确认页上已经多久（取最久的那个页面）。
    pub fn consent_age(&self) -> Option<Duration> {
        self.st.consent_age()
    }

    /// 在页面里执行一段表达式并取回它的值（必须是可序列化的）。
    pub fn eval(&mut self, session: &str, expression: &str, timeout: Duration) -> Result<Value> {
        let res = self.call(
            Some(session),
            "Runtime.evaluate",
            json!({
                "expression": expression,
                "awaitPromise": true,
                "returnByValue": true,
            }),
            timeout,
        )?;
        if let Some(exc) = res.get("exceptionDetails") {
            let text = exc["exception"]["description"]
                .as_str()
                .or(exc["text"].as_str())
                .unwrap_or("未知异常");
            let brief: String = text.chars().take(200).collect();
            bail!("页面脚本异常: {brief}");
        }
        Ok(res["result"]["value"].clone())
    }

    /// 导航到 `url`。**只发不等**。
    ///
    /// `Page.navigate` 要等导航有结果才返回，而被守卫拦下的文档请求得等这里
    /// 回去处理事件之后才会放行 —— 等它的响应就是互相等。导航成不成功交给
    /// [`Self::wait_ready`]：看主文档有没有加载失败，再看页面状态。
    pub fn navigate(&mut self, session: &str, url: &str) -> Result<()> {
        self.st.obs.nav_failed = None;
        if let Some(s) = self.st.sessions.get_mut(session) {
            s.wait_commit = Some(s.commits + 1);
        }
        self.cdp
            .send(Some(session), "Page.navigate", json!({ "url": url }));
        Ok(())
    }

    /// 等新页面可用：主框架提交过、DOM 解析并执行完脚本（`interactive`）。
    ///
    /// 不等 `complete`：它要等所有图片和统计脚本，任何一个挂起都会把整次签到
    /// 拖到超时。真正需要的按钮由调用方再按自己的时限去找。
    pub fn wait_ready(&mut self, session: &str, timeout: Duration) -> Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(e) = &self.st.obs.nav_failed {
                bail!("页面打不开: {e}");
            }
            if self.st.obs.gone {
                bail!("浏览器在页面加载完成前退出");
            }
            if let Some(b) = &self.st.obs.blocked {
                bail!("页面被导航守卫拦截: {b}");
            }
            let committed = self
                .st
                .sessions
                .get(session)
                .is_none_or(|s| s.wait_commit.is_none_or(|t| s.commits >= t));
            if committed
                && self
                    .eval(session, "document.readyState", Duration::from_secs(5))
                    .is_ok_and(|v| v == "interactive" || v == "complete")
            {
                return Ok(());
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                // 当前地址可能停在带授权码的回调页上，只能以脱敏形式进日志
                bail!(
                    "页面加载超时（当前 {}）",
                    template::redact(&self.session_url(session))
                );
            }
            self.poll(left.min(Duration::from_millis(250)));
        }
    }

    /// 等页面元素出现并返回它的中心点；到期限还没出现返回 `None`。
    pub fn locate(
        &mut self,
        session: &str,
        finder: &str,
        timeout: Duration,
    ) -> Result<Option<Point>> {
        let deadline = Instant::now() + timeout;
        loop {
            if self.st.obs.gone {
                bail!("浏览器已退出");
            }
            if let Ok(Value::Object(pt)) = self.eval(session, finder, Duration::from_secs(5))
                && let (Some(x), Some(y)) = (pt["x"].as_f64(), pt["y"].as_f64())
            {
                return Ok(Some(Point { x, y }));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            self.poll(Duration::from_millis(200));
        }
    }

    /// 在指定位置发出真实的鼠标点击。
    ///
    /// 必须用输入事件而不是脚本里的 `element.click()`：`window.open` 需要
    /// 「用户手势」，脚本点击不算，弹窗会被浏览器的弹窗拦截器挡掉。
    pub fn click_at(&mut self, session: &str, point: Point) -> Result<()> {
        for (kind, extra) in [
            ("mouseMoved", json!({})),
            ("mousePressed", json!({ "button": "left", "clickCount": 1 })),
            (
                "mouseReleased",
                json!({ "button": "left", "clickCount": 1 }),
            ),
        ] {
            let mut params = json!({ "type": kind, "x": point.x, "y": point.y });
            for (k, v) in extra.as_object().expect("上面构造的是对象") {
                params[k] = v.clone();
            }
            self.call(
                Some(session),
                "Input.dispatchMouseEvent",
                params,
                Duration::from_secs(5),
            )?;
        }
        Ok(())
    }

    /// 等待元素出现并点击；到期限还没出现返回 [`Click::NotFound`]。
    pub fn click(&mut self, session: &str, finder: &str, timeout: Duration) -> Result<Click> {
        match self.locate(session, finder, timeout)? {
            Some(point) => {
                self.click_at(session, point)?;
                Ok(Click::Clicked)
            }
            None => Ok(Click::NotFound),
        }
    }

    /// 第一条成功完成且命中指定前缀的接口请求。
    pub fn hit(&self, api: &str) -> Option<&ApiHit> {
        self.st.obs.hits.iter().find(|h| h.api == api && !h.failed)
    }

    /// 命中指定前缀的请求是否在网络层失败过（连接被重置、被拦截等）。
    /// 回执请求已经发出并且失败了，就不必再等到超时。
    pub fn hit_failed(&self, api: &str) -> bool {
        self.st.obs.hits.iter().any(|h| h.api == api && h.failed)
    }

    pub fn read_body(&mut self, hit: &ApiHit) -> Result<Value> {
        let mut last_err = None;
        // 响应体偶尔在 loadingFinished 之后才可读，稍等重试两次
        for attempt in 0..3 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(300));
            }
            match self.call(
                Some(&hit.session),
                "Network.getResponseBody",
                json!({ "requestId": hit.request_id }),
                Duration::from_secs(10),
            ) {
                Ok(v) => {
                    let body = v["body"].as_str().unwrap_or_default();
                    return serde_json::from_str(body)
                        .map_err(|e| anyhow!("接口 {} 的响应不是 JSON: {e}", hit.api));
                }
                Err(e) => last_err = Some(e),
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow!("接口 {} 的响应读不到", hit.api)))
    }

    /// 关掉流程中开出的弹窗。
    pub fn close_popups(&mut self) {
        let popups: Vec<(String, String)> = self
            .st
            .sessions
            .iter()
            .filter(|(_, s)| s.kind == TargetKind::Popup)
            .map(|(sid, s)| (sid.clone(), s.target_id.clone()))
            .collect();
        for (sid, target) in popups {
            self.st.sessions.remove(&sid);
            self.cdp
                .send(None, "Target.closeTarget", json!({ "targetId": target }));
        }
    }

    /// 诊断摘要：只含主机与路径，不含查询串。
    pub fn diagnostics(&self) -> Value {
        json!({
            "nav": self.st.obs.nav,
            "blocked": self.st.obs.blocked,
            "interactive": self.st.obs.interactive.as_ref().map(|i| {
                format!("{} ({}{})", i.method, i.host, i.path)
            }),
            "final": self.st.sessions.values().map(|s| template::redact(&s.url)).collect::<Vec<_>>(),
        })
    }
}

impl FlowState {
    fn attach(
        &mut self,
        cdp: &mut Cdp,
        session: &str,
        target_id: &str,
        kind: TargetKind,
        resume: bool,
    ) {
        cdp.send(Some(session), "Page.enable", json!({}));
        cdp.send(Some(session), "Runtime.enable", json!({}));
        cdp.send(
            Some(session),
            "Network.enable",
            json!({
                "maxTotalBufferSize": 20_000_000,
                "maxResourceBufferSize": 5_000_000,
            }),
        );
        if let Some((ua, meta)) = &self.ua {
            let mut params = json!({ "userAgent": ua });
            if let Some(m) = meta {
                params["userAgentMetadata"] = m.clone();
            }
            cdp.send(Some(session), "Emulation.setUserAgentOverride", params);
        }
        // 只拦文档请求。拦全部请求会让「在页面里发请求并等待结果」的脚本
        // 自己等自己：那个请求被暂停，而放行它的代码正排在脚本后面。
        cdp.send(
            Some(session),
            "Fetch.enable",
            json!({
                "patterns": [{ "urlPattern": "*", "resourceType": "Document", "requestStage": "Request" }]
            }),
        );
        let first = self.sessions.is_empty();
        self.sessions.insert(
            session.to_string(),
            Session {
                target_id: target_id.to_string(),
                kind: if first && kind == TargetKind::Popup {
                    // 没有主页面时接到的第一个页面就是主页面
                    TargetKind::Main
                } else {
                    kind
                },
                frame_id: None,
                url: String::new(),
                subframes: HashSet::new(),
                pending: HashMap::new(),
                docs: HashMap::new(),
                commits: 0,
                wait_commit: None,
                consent_since: None,
            },
        );
        if resume {
            cdp.send(Some(session), "Runtime.runIfWaitingForDebugger", json!({}));
        }
    }

    fn main_session(&self) -> Option<String> {
        self.sessions
            .iter()
            .find(|(_, s)| s.kind == TargetKind::Main)
            .map(|(id, _)| id.clone())
    }

    fn session_url(&self, session: &str) -> String {
        self.sessions
            .get(session)
            .map(|s| s.url.clone())
            .unwrap_or_default()
    }

    fn consent_age(&self) -> Option<Duration> {
        self.sessions
            .values()
            .filter_map(|s| s.consent_since)
            .map(|t| t.elapsed())
            .max()
    }

    /// 处理一条事件。这里只能用「发出不等」的命令：本函数在等待别的命令响应
    /// 时也会被调用，再套一层等待就会互相卡住。
    fn handle(&mut self, cdp: &mut Cdp, ev: Event) {
        match ev.method.as_str() {
            "Fetch.requestPaused" => self.on_request_paused(cdp, &ev),
            "Network.requestWillBeSent" => self.on_request_sent(&ev),
            "Network.responseReceived" => self.on_response(&ev),
            "Network.loadingFinished" => self.on_loading_end(&ev, false),
            "Network.loadingFailed" => self.on_loading_end(&ev, true),
            "Page.frameNavigated" => self.on_navigated(cdp, &ev),
            "Page.frameAttached" => {
                if let Some(sid) = ev.session_id.as_deref()
                    && let Some(frame) = ev.params["frameId"].as_str()
                    && let Some(s) = self.sessions.get_mut(sid)
                {
                    s.subframes.insert(frame.to_string());
                }
            }
            "Target.attachedToTarget" => self.on_attached(cdp, &ev),
            "Target.detachedFromTarget" => {
                if let Some(sid) = ev.params["sessionId"].as_str() {
                    self.sessions.remove(sid);
                }
            }
            _ => {}
        }
    }

    /// 导航守卫的第一道：请求发出前判定。
    fn on_request_paused(&mut self, cdp: &mut Cdp, ev: &Event) {
        let Some(sid) = ev.session_id.as_deref() else {
            return;
        };
        let request_id = ev.params["requestId"].as_str().unwrap_or_default();
        if request_id.is_empty() {
            return;
        }
        let url = ev.params["request"]["url"].as_str().unwrap_or_default();
        // 暂停的请求必须给个答复，否则这次加载会一直停着
        if url.is_empty() || is_non_network(url) {
            cdp.send(
                Some(sid),
                "Fetch.continueRequest",
                json!({ "requestId": request_id }),
            );
            return;
        }
        let frame_id = ev.params["frameId"].as_str().unwrap_or_default();
        // 只有明确是子框架才按子框架处理。主框架 id 在第一次提交之前还不知道，
        // 那期间的文档请求一律当主框架看待：宁可多拦，不可放过。
        let is_subframe = self.sessions.get(sid).is_some_and(|s| {
            s.subframes.contains(frame_id)
                || s.frame_id.as_deref().is_some_and(|main| main != frame_id)
        });
        let verdict = if self.tpl.check_nav(url).is_ok() {
            None
        } else if !is_subframe {
            Some("主框架导航不在模板声明的范围内")
        } else if template::is_private_literal(url) {
            Some("子框架指向本机或私网地址")
        } else {
            None
        };
        match verdict {
            None => {
                cdp.send(
                    Some(sid),
                    "Fetch.continueRequest",
                    json!({ "requestId": request_id }),
                );
            }
            Some(reason) => {
                if self.obs.blocked.is_none() {
                    self.obs.blocked = Some(format!("{}：{reason}", template::redact(url)));
                }
                cdp.send(
                    Some(sid),
                    "Fetch.failRequest",
                    json!({ "requestId": request_id, "errorReason": "BlockedByClient" }),
                );
            }
        }
    }

    /// 请求发出：受关注的接口从这一刻起就在册，主框架文档另记地址。
    ///
    /// 回执请求必须现在就记。对端处理完直接断开连接时（「提交后回执丢失」），
    /// 不会有「收到响应」这一步；等那时才记，这次失败就看不见了，调用方只能
    /// 干等到超时才知道结果不明。
    fn on_request_sent(&mut self, ev: &Event) {
        let Some(sid) = ev.session_id.as_deref() else {
            return;
        };
        let request_id = ev.params["requestId"].as_str().unwrap_or_default();
        if request_id.is_empty() {
            return;
        }
        let url = ev.params["request"]["url"].as_str().unwrap_or_default();
        let Some(s) = self.sessions.get_mut(sid) else {
            return;
        };
        // 同一个请求被重定向时这里会再来一次：以最终地址为准
        match api_of(&self.interest, &path_of(url)) {
            Some(api) => {
                s.pending
                    .insert(request_id.to_string(), (api.to_string(), 0));
            }
            None => {
                s.pending.remove(request_id);
            }
        }
        // 主框架文档：加载失败时才能报出是哪个地址打不开
        if ev.params["type"] == "Document" {
            let frame_id = ev.params["frameId"].as_str().unwrap_or_default();
            let is_subframe = s.subframes.contains(frame_id)
                || s.frame_id.as_deref().is_some_and(|m| m != frame_id);
            if !is_subframe && !is_non_network(url) {
                s.docs.insert(request_id.to_string(), template::redact(url));
            }
        }
    }

    /// 收到响应：补上状态码。loadingFinished / loadingFailed 不带响应信息，
    /// 状态码只在这里拿得到。
    fn on_response(&mut self, ev: &Event) {
        let Some(sid) = ev.session_id.as_deref() else {
            return;
        };
        let request_id = ev.params["requestId"].as_str().unwrap_or_default();
        let status = ev.params["response"]["status"].as_i64().unwrap_or(0);
        if let Some(s) = self.sessions.get_mut(sid)
            && let Some(entry) = s.pending.get_mut(request_id)
        {
            entry.1 = status;
        }
    }

    fn on_loading_end(&mut self, ev: &Event, failed: bool) {
        let Some(sid) = ev.session_id.as_deref() else {
            return;
        };
        let request_id = ev.params["requestId"].as_str().unwrap_or_default();
        let Some(s) = self.sessions.get_mut(sid) else {
            return;
        };
        // 主框架文档没加载成功：这一次导航失败了
        if failed
            && let Some(url) = s.docs.remove(request_id)
            && self.obs.nav_failed.is_none()
        {
            let why = ev.params["errorText"].as_str().unwrap_or("未知原因");
            self.obs.nav_failed = Some(format!("{url}（{why}）"));
        }
        if !failed {
            s.docs.remove(request_id);
        }
        let Some((api, status)) = s.pending.remove(request_id) else {
            return;
        };
        self.obs.hits.push(ApiHit {
            session: sid.to_string(),
            request_id: request_id.to_string(),
            api,
            status,
            failed,
        });
    }

    /// 导航守卫的第二道：页面跳转后再核对一次。
    fn on_navigated(&mut self, cdp: &mut Cdp, ev: &Event) {
        let Some(sid) = ev.session_id.clone() else {
            return;
        };
        let frame = &ev.params["frame"];
        if frame.get("parentId").is_some() {
            if let (Some(id), Some(s)) = (frame["id"].as_str(), self.sessions.get_mut(&sid)) {
                s.subframes.insert(id.to_string());
            }
            return;
        }
        let (Some(frame_id), Some(url)) = (frame["id"].as_str(), frame["url"].as_str()) else {
            return;
        };
        let Some(s) = self.sessions.get_mut(&sid) else {
            return;
        };
        s.frame_id = Some(frame_id.to_string());
        s.url = url.to_string();
        s.commits += 1;
        if is_non_network(url) {
            // 导航失败后浏览器显示的错误页也算这一类
            if url.starts_with("chrome-error:") && self.obs.nav_failed.is_none() {
                self.obs.nav_failed = Some("浏览器显示错误页（地址打不开）".into());
            }
            s.consent_since = None;
            return;
        }
        let parsed = match Url::parse(url) {
            Ok(u) => u,
            Err(_) => return,
        };
        let host = parsed.host_str().unwrap_or_default();
        let path = parsed.path();
        let redacted = template::redact(url);
        if self.obs.blocked.is_none() && self.tpl.check_nav(url).is_err() {
            self.obs.blocked = Some(format!("{redacted}：主框架导航不在模板声明的范围内"));
            cdp.send(Some(&sid), "Page.stopLoading", json!({}));
        }
        if self.obs.interactive.is_none()
            && let Some(m) = self
                .tpl
                .methods
                .iter()
                .find(|m| m.interactive_hit(host, path).is_some())
        {
            self.obs.interactive = Some(Interactive {
                method: m.id.clone(),
                host: host.to_string(),
                path: path.to_string(),
            });
        }
        let Some(s) = self.sessions.get_mut(&sid) else {
            return;
        };
        if self
            .tpl
            .methods
            .iter()
            .any(|m| m.on_consent_page(host, path))
        {
            s.consent_since.get_or_insert_with(Instant::now);
        } else {
            s.consent_since = None;
        }
        if self.obs.nav.last().is_none_or(|l| l != &redacted) {
            self.obs.nav.push(redacted);
            if self.obs.nav.len() > NAV_TRACE {
                self.obs.nav.remove(0);
            }
        }
    }

    fn on_attached(&mut self, cdp: &mut Cdp, ev: &Event) {
        let Some(new_sid) = ev.params["sessionId"].as_str() else {
            return;
        };
        let info = &ev.params["targetInfo"];
        let target_id = info["targetId"].as_str().unwrap_or_default();
        let waiting = ev.params["waitingForDebugger"].as_bool().unwrap_or(false);
        if info["type"] != "page" {
            // worker、内嵌框架等不是独立页面，没有自己的顶层导航，直接放行
            cdp.send(Some(new_sid), "Runtime.runIfWaitingForDebugger", json!({}));
            return;
        }
        // 已经在管的页面不重复接管。重新接管会清掉它的导航状态，而去问一个
        // 正卡在导航里的页面要框架树只会白等到超时。
        if self.sessions.contains_key(new_sid)
            || self.sessions.values().any(|s| s.target_id == target_id)
        {
            if waiting {
                cdp.send(Some(new_sid), "Runtime.runIfWaitingForDebugger", json!({}));
            }
            return;
        }
        self.popups += 1;
        self.attach(cdp, new_sid, target_id, TargetKind::Popup, waiting);
    }
}

/// 构造一段页面脚本：在站点页面里发起同源请求并取回 `{status, body}`。
pub fn js_fetch(method: &str, path: &str) -> String {
    let method = serde_json::to_string(method).expect("方法名可序列化");
    let path = serde_json::to_string(path).expect("路径可序列化");
    format!(
        r#"(async () => {{
  try {{
    const r = await fetch({path}, {{ method: {method}, credentials: 'include', cache: 'no-store' }});
    const t = await r.text();
    let body = null;
    try {{ body = JSON.parse(t); }} catch {{}}
    return {{ status: r.status, body }};
  }} catch (e) {{
    return {{ status: 0, error: String(e) }};
  }}
}})()"#
    )
}

/// 构造一段页面脚本：清掉指定的 localStorage 键。
pub fn js_clear_keys(keys: &[String]) -> String {
    let keys = serde_json::to_string(keys).expect("键名可序列化");
    format!(
        r#"(() => {{
  try {{
    for (const k of {keys}) localStorage.removeItem(k);
    return true;
  }} catch (e) {{ return false; }}
}})()"#
    )
}

/// 构造一段页面脚本：找到文本包含 `text` 的可点击控件，返回它的中心点。
///
/// 用「文本包含、不区分大小写」而不是写死的 class 或 id：官网的 class 名
/// 带构建哈希，改一次版就变；而按钮上的「GitHub」是给所有人看的，最稳定。
pub fn js_find_clickable(text: &str) -> String {
    let text = serde_json::to_string(&text.to_lowercase()).expect("文本可序列化");
    format!(
        r#"(() => {{
  const want = {text};
  const els = [...document.querySelectorAll('button, [role="button"], input[type="submit"]')];
  const b = els.find((e) => !e.disabled && (e.textContent || e.value || '').toLowerCase().includes(want));
  if (!b) return null;
  b.scrollIntoView({{ block: 'center' }});
  const r = b.getBoundingClientRect();
  if (r.width === 0 || r.height === 0) return null;
  return {{ x: r.left + r.width / 2, y: r.top + r.height / 2 }};
}})()"#
    )
}

/// 构造一段页面脚本：读 `navigator.userAgent` 与 Client Hints。
pub fn js_user_agent() -> &'static str {
    "(() => ({ ua: navigator.userAgent, ch: navigator.userAgentData ? navigator.userAgentData.toJSON() : null }))()"
}

#[cfg(test)]
mod tests {
    use super::api_of;

    fn interest() -> Vec<String> {
        // 顺序与适配器里一致：签到接口排在状态接口前面
        vec![
            "/api/checkin".into(),
            "/api/checkin/status".into(),
            "/api/user/self".into(),
        ]
    }

    #[test]
    fn status_query_is_not_mistaken_for_the_checkin_receipt() {
        // 状态查询的路径以签到接口为前缀：必须认成状态查询，哪怕它排在后面
        assert_eq!(
            api_of(&interest(), "/api/checkin/status"),
            Some("/api/checkin/status")
        );
        assert_eq!(api_of(&interest(), "/api/checkin"), Some("/api/checkin"));
    }

    #[test]
    fn prefix_must_end_on_a_path_boundary() {
        // `/api/checkin/summary` 不是 `/api/checkin`，`/api/checkins` 也不是
        assert_eq!(api_of(&interest(), "/api/checkins"), None);
    }

    #[test]
    fn unrelated_paths_match_nothing() {
        assert_eq!(api_of(&interest(), "/"), None);
        assert_eq!(api_of(&interest(), "/api/user"), None);
    }
}
