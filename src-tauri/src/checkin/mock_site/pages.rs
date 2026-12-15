use super::*;

/// 登录提供方（模拟 GitHub / Linux DO）。
pub(super) fn idp(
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
pub(super) fn login_page(s: &MockState) -> String {
    let ignore = s.ignore_first_click;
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
setTimeout(() => localStorage.setItem('status', JSON.stringify({{github_client_id:'mock',linuxdo_client_id:'mock'}})), 300);
async function start(p) {{
  if ({ignore} && !sessionStorage.getItem('clicked')) {{ sessionStorage.setItem('clicked','1'); return; }}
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
pub(super) fn callback_page(path: &str) -> String {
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
pub(super) fn console_page() -> String {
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

/// New API 一族的签到页：按钮文案与上游前端一致，签完再刷新一次状态。
pub(super) fn newapi_console_page() -> String {
    r#"<!doctype html><meta charset="utf-8"><title>console</title>
<h1>控制台</h1>
<button onclick="doCheckin()">立即签到</button><p id="msg"></p>
<script>
async function doCheckin() {
  const r = await fetch('/api/user/checkin', { method: 'POST', credentials: 'include' });
  const j = await r.json();
  document.getElementById('msg').textContent = j.success ? '签到成功' : j.message;
}
</script>"#
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 页面里的 `<script>` 是 JavaScript。混进 Rust 语法后浏览器会整段拒绝执行，
    /// 表现成「页面打开了但什么都没发生」——曾经就是这么把回调接口憋死的：
    /// 回调页脚本第一行是 `pub(super) const q = ...`，于是 `/api/oauth/*` 从来没被
    /// 调用过，端到端每个用例都等满生产的 10 分钟授权超时，CI 挂了整整一小时。
    #[test]
    fn scripts_contain_no_rust_syntax() {
        let state = MockState::default();
        let pages = [
            ("登录页", login_page(&state)),
            ("回调页", callback_page("/oauth/github")),
            ("控制台页", console_page()),
            ("New API 控制台页", newapi_console_page()),
        ];
        for (name, html) in pages {
            for (i, block) in html.split("<script>").skip(1).enumerate() {
                let js = block.split("</script>").next().unwrap_or_default();
                for bad in ["pub(super)", "pub(crate)", "let mut ", "fn ", "&mut "] {
                    assert!(
                        !js.contains(bad),
                        "{name} 第 {} 段脚本里混进了 Rust 语法：{bad}",
                        i + 1
                    );
                }
            }
        }
    }

    /// 回调页必须真的去调回调接口：端到端的「登录完成」全靠这一条请求。
    #[test]
    fn callback_page_calls_the_callback_api() {
        let html = callback_page("/oauth/linuxdo");
        assert!(
            html.contains("fetch('/api/oauth/linuxdo"),
            "回调页没有调用回调接口"
        );
        assert!(
            html.contains("const q = new URLSearchParams"),
            "参数解析被改坏了"
        );
    }
}
