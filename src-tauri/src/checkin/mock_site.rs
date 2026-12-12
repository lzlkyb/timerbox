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
    /// 下一次命中的接口按这个模式处理
    pub fail: FailMode,

    pub logins: u32,
    pub logouts: u32,
    pub checkin_calls: u32,
    /// 最近一次请求的 User-Agent
    pub last_ua: String,
    /// 最近一次签发的站点会话 id（明文）。用来验证它没有以明文落盘。
    pub last_session: String,
    /// 请求轨迹：`METHOD path`
    pub requests: Vec<String>,

    issued_states: Vec<String>,
    /// 有效的站点会话。测试可以直接清空它来模拟站点让会话失效。
    pub sessions: HashSet<String>,
    checked_day: Option<u32>,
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
                        // 每个连接一个线程：浏览器会同时开好几条 keep-alive 连接
                        let state = Arc::clone(&state);
                        std::thread::spawn(move || serve(stream, state));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Err(_) => break,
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

struct Request {
    method: String,
    path: String,
    query: HashMap<String, String>,
    cookies: HashMap<String, String>,
    ua: String,
}

struct Response {
    status: u16,
    content_type: &'static str,
    body: String,
    set_cookie: Vec<String>,
    location: Option<String>,
}

fn json(status: u16, body: impl Into<String>, set_cookie: Vec<String>) -> Option<Response> {
    Some(Response {
        status,
        content_type: "application/json; charset=utf-8",
        body: body.into(),
        set_cookie,
        location: None,
    })
}

fn html(body: String) -> Option<Response> {
    Some(Response {
        status: 200,
        content_type: "text/html; charset=utf-8",
        body,
        set_cookie: Vec::new(),
        location: None,
    })
}

fn redirect(location: String, set_cookie: Vec<String>) -> Option<Response> {
    Some(Response {
        status: 302,
        content_type: "text/html; charset=utf-8",
        body: String::new(),
        set_cookie,
        location: Some(location),
    })
}

fn serve(mut stream: TcpStream, state: Arc<Mutex<MockState>>) {
    // 空闲连接超时后关掉，不让线程一直挂着
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    loop {
        let Some(req) = read_request(&mut stream) else {
            return;
        };
        let Some(resp) = handle(&state, &req) else {
            // 故障注入：不回响应，直接断开
            let _ = stream.shutdown(Shutdown::Both);
            return;
        };
        if write_response(&mut stream, &resp).is_err() {
            return;
        }
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..p]).to_string();
            return Some(parse_request(&head));
        }
        if buf.len() > 64 * 1024 {
            return None;
        }
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

fn parse_request(head: &str) -> Request {
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or_default();
    let mut it = first.split(' ');
    let method = it.next().unwrap_or_default().to_string();
    let target = it.next().unwrap_or_default();
    let (path, query_str) = target.split_once('?').unwrap_or((target, ""));

    let mut r = Request {
        method,
        path: path.to_string(),
        query: HashMap::new(),
        cookies: HashMap::new(),
        ua: String::new(),
    };
    for kv in query_str.split('&').filter(|s| !s.is_empty()) {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        r.query.insert(k.to_string(), v.to_string());
    }
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.to_ascii_lowercase().as_str() {
            "cookie" => {
                for kv in value.split("; ") {
                    let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
                    r.cookies.insert(k.to_string(), v.to_string());
                }
            }
            "user-agent" => r.ua = value.to_string(),
            _ => {}
        }
    }
    r
}

fn write_response(stream: &mut TcpStream, r: &Response) -> std::io::Result<()> {
    let reason = match r.status {
        200 => "OK",
        302 => "Found",
        401 => "Unauthorized",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "",
    };
    let mut head = format!(
        "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n",
        r.status,
        r.content_type,
        r.body.len()
    );
    for c in &r.set_cookie {
        head.push_str("Set-Cookie: ");
        head.push_str(c);
        head.push_str("\r\n");
    }
    if let Some(loc) = &r.location {
        head.push_str("Location: ");
        head.push_str(loc);
        head.push_str("\r\n");
    }
    head.push_str("Connection: keep-alive\r\n\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(r.body.as_bytes())?;
    stream.flush()
}

fn handle(state: &Arc<Mutex<MockState>>, req: &Request) -> Option<Response> {
    let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
    s.last_ua = req.ua.clone();
    s.requests.push(format!("{} {}", req.method, req.path));
    if s.requests.len() > 400 {
        s.requests.remove(0);
    }

    let path = req.path.as_str();
    match (req.method.as_str(), path) {
        ("GET", "/login") => html(login_page(&s)),
        ("GET", "/") => html(console_page()),
        ("GET", "/api/oauth/state") => {
            if s.slow_state {
                std::thread::sleep(Duration::from_secs(8));
            }
            let issued = format!("st{}", s.issued_states.len() + 1);
            s.issued_states.push(issued.clone());
            json(
                200,
                format!(r#"{{"success":true,"message":"","data":"{issued}"}}"#),
                vec!["state_sess=1; Path=/; HttpOnly".into()],
            )
        }
        ("GET", p) if p.starts_with("/api/oauth/") => oauth_callback(&mut s, &req.query),
        ("GET", "/api/user/logout") => logout(&mut s, &req.cookies),
        ("GET", "/api/user/self") => {
            if s.logged_in(&req.cookies) {
                json(200, self_json(), Vec::new())
            } else {
                json(401, r#"{"message":"未登录","success":false}"#, Vec::new())
            }
        }
        ("POST", "/api/checkin") => checkin(&mut s, &req.cookies),
        ("GET", "/api/checkin/status") => {
            if !s.logged_in(&req.cookies) {
                return json(401, r#"{"message":"未登录","success":false}"#, Vec::new());
            }
            json(
                200,
                format!(
                    r#"{{"success":true,"data":{{"checked_in":{},"day":{}}}}}"#,
                    s.checked_in_today(),
                    s.day
                ),
                Vec::new(),
            )
        }
        (method, p) if p.starts_with("/idp/") => idp(&mut s, method, p, &req.query, &req.cookies),
        ("GET", p) if p.starts_with("/oauth/") => html(callback_page(p)),
        ("GET", "/favicon.ico") => json(404, "", Vec::new()),
        _ => json(
            404,
            r#"{"success":false,"message":"not found"}"#,
            Vec::new(),
        ),
    }
}

/// `/api/user/self` 的响应：用户对象，不带签到字段（与官网一致，登录态探测是只读的）。
fn self_json() -> String {
    format!(
        r#"{{"success":true,"message":"","data":{{"id":{ACCOUNT_ID},"username":"{ACCOUNT_NAME}","display_name":"{ACCOUNT_NAME}"}}}}"#
    )
}

/// 登录回调接口：官网前端在这一步把用户对象存进 localStorage，
/// 并在 `checked_in` 为 true 时提示「签到成功」。
fn oauth_callback(s: &mut MockState, query: &HashMap<String, String>) -> Option<Response> {
    let issued = query
        .get("state")
        .is_some_and(|st| s.issued_states.iter().any(|x| x == st));
    if !issued {
        return json(
            200,
            r#"{"success":false,"message":"state is invalid"}"#,
            Vec::new(),
        );
    }
    let state = query.get("state").cloned().unwrap_or_default();
    s.issued_states.retain(|x| *x != state);

    let (grant, sid) = s.login();
    match s.take_fail() {
        FailMode::DropAfterApi => return None,
        FailMode::Api500 => {
            return json(
                500,
                r#"{"success":false,"message":"internal error"}"#,
                Vec::new(),
            );
        }
        FailMode::None => {}
    }
    let message = if !grant && s.explicit_already {
        "今日已签到"
    } else {
        ""
    };
    json(
        200,
        format!(
            r#"{{"success":true,"message":"{message}","data":{{"id":{ACCOUNT_ID},"username":"{ACCOUNT_NAME}","display_name":"{ACCOUNT_NAME}","checked_in":{grant}}}}}"#
        ),
        // 持久 Cookie：跨运行的会话复用靠它
        vec![format!(
            "site_sess={sid}; Max-Age=2592000; Path=/; HttpOnly"
        )],
    )
}

fn logout(s: &mut MockState, cookies: &HashMap<String, String>) -> Option<Response> {
    let had = cookies
        .get("site_sess")
        .is_some_and(|sid| s.sessions.remove(sid));
    s.logouts += 1;
    let mut set_cookie = vec!["site_sess=; Max-Age=0; Path=/; HttpOnly".to_string()];
    if s.expire_provider_on_logout {
        for p in ["github", "linuxdo"] {
            set_cookie.push(format!("idp_{p}=; Max-Age=0; Path=/"));
        }
    }
    // 退出只认「提交之前的临时故障」这一种注入。回执丢失是留给签到与回调接口的，
    // 不能在这里被顺手吃掉 —— 否则「提交后回执丢失」的用例根本复现不出来。
    if s.fail == FailMode::Api500 {
        s.fail = FailMode::None;
        return json(
            500,
            r#"{"success":false,"message":"internal error"}"#,
            set_cookie,
        );
    }
    json(200, format!(r#"{{"success":{had}}}"#), set_cookie)
}

fn checkin(s: &mut MockState, cookies: &HashMap<String, String>) -> Option<Response> {
    if !s.logged_in(cookies) {
        return json(401, r#"{"message":"未登录","success":false}"#, Vec::new());
    }
    s.checkin_calls += 1;
    let grant = !s.checked_in_today();
    if grant {
        s.mark_checked_today();
    }
    match s.take_fail() {
        FailMode::DropAfterApi => return None,
        FailMode::Api500 => {
            return json(
                500,
                r#"{"success":false,"message":"internal error"}"#,
                Vec::new(),
            );
        }
        FailMode::None => {}
    }
    if grant {
        json(
            200,
            r#"{"success":true,"message":"","data":{"checked_in":true}}"#,
            Vec::new(),
        )
    } else {
        json(
            200,
            r#"{"success":true,"message":"今日已签到","data":{"checked_in":false}}"#,
            Vec::new(),
        )
    }
}

/// 登录提供方（模拟 GitHub / Linux DO）。
fn idp(
    s: &mut MockState,
    method: &str,
    path: &str,
    query: &HashMap<String, String>,
    cookies: &HashMap<String, String>,
) -> Option<Response> {
    let mut parts = path.trim_start_matches("/idp/").split('/');
    let provider = parts.next().unwrap_or_default();
    if !matches!(provider, "github" | "linuxdo") {
        return json(404, "", Vec::new());
    }
    match (method, parts.next()) {
        ("GET", Some("authorize")) => {
            let cookie = format!("idp_{provider}");
            let logged = cookies.contains_key(&cookie);
            let state = query.get("state").cloned().unwrap_or_default();
            if logged {
                redirect(
                    format!("/oauth/{provider}?code=c{}&state={state}", s.logins + 1),
                    Vec::new(),
                )
            } else if s.auto_login_provider {
                redirect(
                    format!("/oauth/{provider}?code=c{}&state={state}", s.logins + 1),
                    // 持久 Cookie：模拟用户在提供方「保持登录」
                    vec![format!("{cookie}=ok; Max-Age=31536000; Path=/")],
                )
            } else {
                // 会话过期：提供方要求重新登录
                redirect(format!("/idp/{provider}/login?state={state}"), Vec::new())
            }
        }
        ("GET", Some("login")) => html(format!(
            r#"<!doctype html><meta charset="utf-8"><title>Sign in</title>
<h1>Provider 登录页</h1>
<p>需要输入账号密码或完成二次验证</p>
<button onclick="login()">登录</button>
<script>
async function login() {{
  await fetch('/idp/{provider}/session', {{ method: 'POST', credentials: 'include' }});
  location.href = '/idp/{provider}/authorize?state={}';
}}
</script>"#,
            query.get("state").cloned().unwrap_or_default()
        )),
        ("POST", Some("session")) => json(
            200,
            r#"{"success":true}"#,
            vec![format!("idp_{provider}=ok; Max-Age=31536000; Path=/")],
        ),
        _ => json(404, "", Vec::new()),
    }
}

/// 与官网一致的登录页：按钮先取 state，再 `window.open` 到提供方。
fn login_page(s: &MockState) -> String {
    let button = |provider: &str, label: &str| {
        format!(r#"<button onclick="start('{provider}')">使用 {label} 继续</button>"#)
    };
    let mut buttons = Vec::new();
    if !s.hide_login_button {
        buttons.push(button("github", "GitHub"));
        buttons.push(button("linuxdo", "LinuxDO"));
    }
    let open = if s.evil_popup {
        // 同一台机器上的另一个主机名：不在白名单里，请求必须在发出前被拦下
        format!(
            "window.open('http://localhost:{}/phish?state=' + j.data, '_blank')",
            s.port
        )
    } else {
        "window.open('/idp/' + p + '/authorize?state=' + encodeURIComponent(j.data), '_blank')"
            .to_string()
    };
    format!(
        r#"<!doctype html><meta charset="utf-8"><title>login</title>
<h1>登录页</h1>
<div id="buttons">{}</div><p id="msg"></p>
<script>
async function start(p) {{
  const r = await fetch('/api/oauth/state?mode=login', {{ credentials: 'include' }});
  const j = await r.json();
  if (!j.success) return;
  localStorage.setItem('oauth_mode', 'login');
  {open};
}}
</script>"#,
        buttons.join("")
    )
}

/// 回调页：调用回调接口，按 `checked_in` 显示提示。
fn callback_page(path: &str) -> String {
    let provider = path.trim_start_matches("/oauth/").trim_end_matches('/');
    format!(
        r#"<!doctype html><meta charset="utf-8"><title>callback</title>
<h1>回调页</h1><p id="msg"></p>
<script>
const q = new URLSearchParams(location.search);
const mode = localStorage.getItem('oauth_mode') || 'login';
fetch('/api/oauth/{provider}?code=' + encodeURIComponent(q.get('code')) +
      '&state=' + encodeURIComponent(q.get('state')) + '&mode=' + mode,
      {{ credentials: 'include' }})
  .then((r) => r.text())
  .then((t) => {{
    let j = null;
    try {{ j = JSON.parse(t); }} catch {{}}
    if (j && j.success) {{
      localStorage.setItem('user', JSON.stringify(j.data));
      document.getElementById('msg').textContent =
        j.data.checked_in ? '签到成功，新增额度已到账' : '登录成功！';
      history.replaceState(null, '', '/console');
    }} else {{
      document.getElementById('msg').textContent = j ? j.message : '请求失败';
    }}
  }})
  .catch(() => {{ document.getElementById('msg').textContent = '网络错误'; }});
</script>"#
    )
}

/// 控制台页：有独立的签到按钮（第二种签到类型）。
fn console_page() -> String {
    r#"<!doctype html><meta charset="utf-8"><title>console</title>
<h1>控制台</h1>
<button onclick="doCheckin()">签到</button><p id="msg"></p>
<script>
async function doCheckin() {
  const r = await fetch('/api/checkin', { method: 'POST', credentials: 'include' });
  const j = await r.json();
  document.getElementById('msg').textContent =
    j.success ? (j.data.checked_in ? '签到成功' : (j.message || '已签到')) : j.message;
}
</script>"#
        .to_string()
}
