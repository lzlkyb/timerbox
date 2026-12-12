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

mod js;
mod trace;

pub use js::*;
pub use trace::*;

mod events;
mod inspect;
/// 导航轨迹的保留条数：只用于诊断。
mod nav;

mod requests;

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
    /// 进行中的受关注请求：requestId → 命中的接口前缀、状态码与 `Retry-After`（还没响应时状态码为 0）
    pending: HashMap<String, Pending>,
    /// 进行中的主框架文档请求：requestId -> 脱敏地址
    docs: HashMap<String, String>,
    /// 主框架的导航提交次数
    commits: u32,
    /// navigate 之后要等到的提交次数：旧文档此时还是「已加载」，不能当成新页面
    wait_commit: Option<u32>,
    /// 停在授权确认页上的起始时刻
    consent_since: Option<Instant>,
}

/// 一个进行中的受关注请求。
struct Pending {
    api: String,
    method: String,
    status: i64,
    retry_after: Option<i64>,
}

/// 与 CDP 连接无关的流程状态。单独成结构体是为了能和连接**分开借用**：
/// 等命令响应期间要用它处理事件，同时还得往连接里发命令。
struct FlowState<'a> {
    /// 模板只用来做导航守卫与登录规则判定。借用而不是克隆：用户添加的站点
    /// 模板在配置里、不在内置注册表中，拿不到 `'static`。
    tpl: &'a SiteTemplate,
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
    st: FlowState<'a>,
}

#[cfg(test)]
mod tests;
