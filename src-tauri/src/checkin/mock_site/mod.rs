//! 模拟站点：按 AgentRouter 官网前端的接口形状搭一个本机 HTTP 站点，只在测试里编译。
//!
//! 它和真实站点走的是同一套适配器代码 —— 页面里同样是
//! 「按钮 → `/api/oauth/state` → `window.open` → 提供方 → 回调页 → 回调接口」，
//! 所以这里跑通的分支在生产里同样成立。
//!
//! 故障注入用来重现真实站点上没法按需触发的情形：提交后回执丢失、站点改版、
//! 提供方会话过期、登录入口指向白名单之外。
//!
//! 主机是 `127.0.0.1`，**不会**出现在正式模板的导航白名单里
//! （`template::is_public_host` 挡着）。这里的模板只存在于测试代码中。

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

mod http;
mod pages;
mod routes;

use http::*;
use pages::*;
use routes::*;

/// 站点账号。id 与官网一样是数字。
pub const ACCOUNT_ID: i64 = 42;

pub const ACCOUNT_NAME: &str = "mock-user";

/// 故障注入。命中一次后自动恢复为 `None`。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FailMode {
    #[default]
    None,
    /// 站点处理完签到逻辑后直接断开连接、不回响应 —— 「提交后回执丢失」。
    /// 关键在于**处理完**再断：站点那边已经签到了，只是本机没拿到回执。
    DropAfterApi,
    /// 返回 500
    Api500,
}

#[derive(Debug, Default)]
pub struct MockState {
    /// 站点端口。生成「越界弹窗」的地址时要用：它指向 `localhost`，
    /// 同样能到达本站点 —— 导航守卫要是失效，请求轨迹里就会留下记录。
    pub port: u16,
    /// 站点的业务日。测试推进它来模拟「第二天」。
    pub day: u32,
    /// 提供方在授权入口直接放行，模拟用户刚在授权窗口里登录完。
    /// 关掉它，授权入口就会转到提供方的登录页（会话已过期的情形）。
    pub auto_login_provider: bool,
    pub ignore_first_click: bool,
    pub hide_reward: bool,
    /// 登录签到成功后的前 N 次 `/api/log/self` 读不到今日流水，模拟落账延迟。
    /// 0 表示立即可见。
    pub reward_lag_reads: u32,
    /// `/api/user/self` 返回 200 + HTML 挑战页（模拟阿里云 WAF 拦截）：
    /// 只拦这一条，`/api/log/self` 等其余接口照常，像真实的 AgentRouter 一样。
    pub waf_self: bool,
    /// 已经签过当天时，回调接口用 message 明说「今日已签到」
    pub explicit_already: bool,
    /// 登录页不渲染登录按钮 —— 站点改版
    pub hide_login_button: bool,
    /// 登录按钮把新窗口开到白名单之外的地址 —— 页面被篡改或模板过期
    pub evil_popup: bool,
    /// 取 state 的接口故意变慢：等它返回时浏览器的「用户手势」已经过期，
    /// 登录窗口被弹窗拦截器拦下 —— 点击之后什么都没发生。
    pub slow_state: bool,
    /// 退出站点时顺带让提供方的会话过期
    pub expire_provider_on_logout: bool,
    /// 已经用过的 state。浏览器会重试「连接被重置、没收到任何字节」的 GET，
    /// 靠它把重试认出来，给同样的结果而不是「state 无效」。
    consumed_states: Vec<String>,
    /// 下一次命中的接口按这个模式处理
    pub fail: FailMode,

    pub logins: u32,
    pub logouts: u32,
    pub checkin_calls: u32,
    pub missing_status: bool,
    pub stale_after_submit: bool,
    /// 最近一次请求的 User-Agent
    pub last_ua: String,
    /// 最近一次签发的站点会话 id（明文）。用来验证它没有以明文落盘。
    pub last_session: String,
    /// 请求轨迹：`METHOD path`
    pub requests: Vec<String>,

    issued_states: Vec<String>,
    /// 签发过的 state 总数。**不能用 `issued_states.len()` 代替**：用过的 state
    /// 会被从列表里移除，长度会回到 0，下一次签发的又变成 `st1`，与同一站点上
    /// 前一次登录撞号 —— 表现是「先绑定、第二天重登」的用例稳定报
    /// `state is invalid`。
    states_issued: u32,
    /// 有效的站点会话。测试可以直接清空它来模拟站点让会话失效。
    pub sessions: HashSet<String>,
    checked_day: Option<u32>,
    /// 还剩几次 `/api/log/self` 请求看不到今日奖励（模拟流水落账延迟）。
    reward_lag_left: u32,
}

impl MockState {
    pub fn checked_in_today(&self) -> bool {
        self.checked_day == Some(self.day)
    }

    /// 假装当天已经在别的客户端签过了
    pub fn mark_checked_today(&mut self) {
        self.checked_day = Some(self.day);
    }

    fn login(&mut self) -> (bool, String) {
        self.logins += 1;
        let grant = self.checked_day != Some(self.day);
        if grant {
            self.checked_day = Some(self.day);
            self.reward_lag_left = self.reward_lag_reads;
        }
        let sid = format!("sess-{}", uuid::Uuid::new_v4().simple());
        self.sessions.insert(sid.clone());
        self.last_session = sid.clone();
        (grant, sid)
    }

    fn logged_in(&self, cookies: &HashMap<String, String>) -> bool {
        cookies
            .get("site_sess")
            .is_some_and(|sid| self.sessions.contains(sid))
    }

    fn take_fail(&mut self) -> FailMode {
        std::mem::take(&mut self.fail)
    }
}

pub struct MockSite {
    /// `http://127.0.0.1:<port>`
    pub origin: String,
    pub state: Arc<Mutex<MockState>>,
    stop: Arc<AtomicBool>,
}

impl Drop for MockSite {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

pub fn start() -> MockSite {
    let listener = TcpListener::bind("127.0.0.1:0").expect("绑定回环端口");
    listener.set_nonblocking(true).expect("设置非阻塞");
    let origin = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let state = Arc::new(Mutex::new(MockState {
        port: listener.local_addr().unwrap().port(),
        ..MockState::default()
    }));
    let stop = Arc::new(AtomicBool::new(false));
    {
        let state = Arc::clone(&state);
        let stop = Arc::clone(&stop);
        std::thread::spawn(move || {
            loop {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                match listener.accept() {
                    Ok((stream, _)) => {
                        // **必须显式设回阻塞**：listener 是 `set_nonblocking(true)` 的，
                        // 而 Windows 上 accept 出来的 socket 会继承这个状态。
                        // 不设的话 `serve` 里第一次 `read` 立刻返回 `WouldBlock`，
                        // 被当成「对端没有发请求」，连接当场被 drop ——
                        // 浏览器看到的就是 `ERR_CONNECTION_RESET` / `ERR_SOCKET_NOT_CONNECTED`。
                        // 表现为随机某个用例失败、单独重跑又好了，且随机器负载变多。
                        if stream.set_nonblocking(false).is_err() {
                            return;
                        }
                        // 每个连接一个线程：浏览器会同时开好几条 keep-alive 连接
                        let state = Arc::clone(&state);
                        std::thread::spawn(move || serve(stream, state));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    // Interrupted：信号打断，接着收。
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    // 其余错误**不能 break**：浏览器会提前建好连接又立刻掐掉（预连接、
                    // 关闭标签页），Windows 上这种连接在 accept 时可能直接返回
                    // WSAECONNRESET。以前这里一 break 就把整个站点下线，后面的页面
                    // 全部 ERR_SOCKET_NOT_CONNECTED —— 表现为随机失败，重跑又好了。
                    // 单个异常连接不该让站点停摆，睡一下继续收即可。
                    Err(_) => std::thread::sleep(Duration::from_millis(20)),
                }
            }
        });
    }
    MockSite {
        origin,
        state,
        stop,
    }
}
