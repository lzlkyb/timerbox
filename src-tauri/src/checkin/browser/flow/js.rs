/// 构造一段页面脚本：在站点页面里发起同源请求并取回 `{status, body}`。
pub fn js_fetch(method: &str, path: &str) -> String {
    let method = serde_json::to_string(method).expect("方法名可序列化");
    let path = serde_json::to_string(path).expect("路径可序列化");
    format!(
        r#"(async () => {{
  try {{
    // 站点前端（axios 默认头）给每个请求都带上 New-API-User，其值取 localStorage.user.id。
    // 不带时 new-api 的会话接口（/api/user/self、/api/log/self、/api/user/logout）会回 401
    // 「未提供 New-Api-User」，已登录会被误判成未登录。
    const headers = {{}};
    try {{
      const uid = JSON.parse(localStorage.getItem('user') || 'null')?.id;
      if (uid !== undefined && uid !== null) headers['New-API-User'] = String(uid);
    }} catch (e) {{}}
    const r = await fetch({path}, {{ method: {method}, credentials: 'include', cache: 'no-store', headers }});
    const t = await r.text();
    let body = null;
    try {{ body = JSON.parse(t); }} catch {{}}
    // 非 JSON（比如阿里云 WAF 的 200 + HTML 滑块页）不能静默当成「空响应」：
    // 把 content-type 和开头一小段原文带回来，判断才能区分「站点说未登录」与「读不到」。
    const ct = (r.headers.get('content-type') || '').split(';')[0].trim().toLowerCase();
    return {{ status: r.status, body, ct, text: body === null ? t.slice(0, 120) : '' }};
  }} catch (e) {{
    return {{ status: 0, error: String(e) }};
  }}
}})()"#
    )
}

/// 构造一段页面脚本：读站点前端存在 `localStorage.user` 里的登录用户对象。
///
/// AgentRouter 的 `/api/user/self` 可能被阿里云 WAF 挡成 200 HTML 滑块页，
/// 但 SPA 登录后已把用户对象写进 localStorage；读不到或不是对象时返回 null。
pub fn js_local_user() -> &'static str {
    r#"(() => {
  try {
    const raw = localStorage.getItem('user');
    if (!raw) return null;
    const u = JSON.parse(raw);
    return u && typeof u === 'object' && !Array.isArray(u) ? u : null;
  } catch (e) { return null; }
})()"#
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

/// AgentRouter 的登录按钮可能先于站点配置渲染。只判断公开登录选项是否就绪。
pub fn agent_login_button(provider: &str, label: &str) -> String {
    let key = match provider {
        "github" => "github_client_id",
        "linuxdo" => "linuxdo_client_id",
        _ => return "null".into(),
    };
    let finder = js_find_clickable(label);
    format!(
        r#"(() => {{
      let id;
      try {{ id = JSON.parse(localStorage.getItem('status'))?.{key}; }} catch {{ return null; }}
      if (!id || id === 'undefined' || id === 'null') return null;
      const point = {finder};
      if (!point) return null;
      const button = document.elementFromPoint(point.x, point.y)?.closest('button, [role="button"], input[type="submit"]');
      return button && !button.disabled && button.getAttribute('aria-disabled') !== 'true' &&
        (button.textContent || button.value || '').toLowerCase().includes({label}) ? point : null;
    }})()"#,
        label = serde_json::to_string(&label.to_lowercase()).unwrap()
    )
}

/// 构造一段页面脚本：读 `navigator.userAgent` 与 Client Hints。
pub fn js_user_agent() -> &'static str {
    "(() => ({ ua: navigator.userAgent, ch: navigator.userAgentData ? navigator.userAgentData.toJSON() : null }))()"
}
