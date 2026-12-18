use super::*;

/// 读一次登录态接口的结论。
pub(super) enum SelfProbe {
    /// 已登录，带着登录态接口返回的用户对象（可信、带余额）
    LoggedIn(Value),
    /// 登录态接口读不到 JSON（被阿里云 WAF 挡成 200 + HTML 挑战页等），
    /// 身份取自站点前端存在 `localStorage.user` 的用户对象。
    ///
    /// 只用于核对账号，**不**能拿它读余额：官网那个对象里的 `quota` 可能是缺失值 0，
    /// 当成余额会把「读不到」显示成「余额为零」。到账一律只认签到流水。
    LoggedInLocal(Value),
    LoggedOut,
    /// 读不出结论：限流、站点出错、请求没发出去。这**不是**「没登录」——
    /// 当成没登录，一次限流就会变成「需要重新授权」，或者跳过退出直接再登一次。
    Unsure(String),
}

pub(super) fn probe_self(flow: &mut Flow, session: &str, input: &RunInput) -> SelfProbe {
    match judge_self(&flow.eval(session, &js_fetch("GET", &input.tpl.self_api), API_TIMEOUT)) {
        Ok(Some(data)) => SelfProbe::LoggedIn(data.clone()),
        Ok(None) => SelfProbe::LoggedOut,
        Err(why) => {
            // 登录态接口被 WAF 拦成 HTML 挑战页：SPA 已把用户对象写进 localStorage，
            // 用它核对账号；「读不到」绝不能当成「未登录」。
            if input.tpl.agentrouter()
                && let Some(user) = local_user(flow, session)
            {
                return SelfProbe::LoggedInLocal(user);
            }
            SelfProbe::Unsure(why)
        }
    }
}

/// 读页面 `localStorage.user` 里的用户对象。没有、不是 JSON 对象或没有账号标识时返回 `None`。
fn local_user(flow: &mut Flow, session: &str) -> Option<Value> {
    let mut v = flow.eval(session, js_local_user(), API_TIMEOUT).ok()?;
    let obj = v.as_object()?;
    if obj.is_empty() {
        return None;
    }
    // 展示名统一落在 `display_name`：官网 localStorage 里的对象有时只有 username。
    if v["display_name"]
        .as_str()
        .is_none_or(|s| s.trim().is_empty())
        && let Some(name) = v["username"].as_str().filter(|s| !s.trim().is_empty())
    {
        v["display_name"] = Value::String(name.to_string());
    }
    Some(v)
}

/// 绑定（没有捕获授权回调时的兜底）用：确认站点登录态并带回用户对象。
///
/// 登录态接口正常时以它为准；被 WAF 拦成非 JSON 时（仅 AgentRouter）退到
/// 页面 `localStorage.user` —— 否则 GitHub 授权后没捕获到回调的路径在 WAF 下
/// 永远确认不了登录。明确说未登录（JSON success=false / 401）时不走这个兜底。
pub(crate) fn bind_user(flow: &mut Flow, session: &str, tpl: &SiteTemplate) -> Option<Value> {
    let read = flow.eval(session, &js_fetch("GET", &tpl.self_api), API_TIMEOUT);
    match judge_self(&read) {
        Ok(Some(data)) => Some(data.clone()),
        Ok(None) => None,
        Err(_) if tpl.agentrouter() => local_user(flow, session),
        Err(_) => None,
    }
}

/// 登录态接口的一次应答说明了什么。
///
/// 返回 `Ok(Some(用户对象))`：已登录；`Ok(None)`：站点明确说了没登录
/// （200 JSON 却没成功、401/403 JSON）；`Err`：说明不了问题（限流、站点出错、
/// 没拿到响应，或者 200 返回的不是 JSON —— 比如 WAF 的 HTML 挑战页）。
/// 把「读不到」判成「没登录」会跳过退出、重复登录，并把已到账的流水写成待确认。
pub(super) fn judge_self(read: &Result<Value>) -> Result<Option<&Value>, String> {
    let v = match read {
        Ok(v) => v,
        Err(e) => return Err(e.to_string()),
    };
    let status = v["status"].as_i64().unwrap_or(0);
    // 正常响应是 JSON 对象；解析失败时 js_fetch 把 body 留成 null 并带回 ct / text 开头。
    if matches!(status, 200 | 401 | 403) && !v["body"].is_object() && !v["body"].is_array() {
        let ct = v["ct"].as_str().unwrap_or("");
        let head = v["text"].as_str().unwrap_or("");
        let kind = if !ct.is_empty() {
            ct
        } else if !head.is_empty() {
            "内容不是 JSON"
        } else {
            "响应为空或不是 JSON"
        };
        return Err(format!(
            "站点返回了非 JSON 响应（{kind}），可能被 WAF 或人机验证拦截"
        ));
    }
    if status == 200 && v["body"]["success"] == true {
        return Ok(Some(&v["body"]["data"]));
    }
    if status == 200 || status == 401 || status == 403 {
        return Ok(None);
    }
    Err(format!("HTTP {status}"))
}

/// 用户对象里的站点额度。模板没有声明怎么读、或这次没读到时为 `None`。
pub(super) fn balance_of(tpl: &SiteTemplate, data: &Value) -> Option<Balance> {
    let spec = tpl.balance.as_ref()?;
    let quota = data[spec.field.as_str()].as_u64()?;
    (spec.per_unit > 0).then_some(Balance {
        quota,
        per_unit: spec.per_unit,
    })
}

/// 再读一次登录态接口取余额。读不到就算了：余额只是附带信息。
pub(super) fn read_balance(flow: &mut Flow, session: &str, input: &RunInput) -> Option<Balance> {
    match probe_self(flow, session, input) {
        SelfProbe::LoggedIn(data)
            if account_id_of(&data, &input.tpl.identity_id) == input.conn.account_id =>
        {
            balance_of(input.tpl, &data)
        }
        _ => None,
    }
}

/// 缺字段、活动关闭或 HTML 挑战页都不能作为「可以提交」的证据。
pub(crate) fn today_state(status: &StatusQuery, response: &Value) -> Option<bool> {
    let body = &response["body"];
    if response["status"] != 200 || body["success"] != true {
        return None;
    }
    let data = &body["data"];
    if data.get("enabled").is_some_and(|v| v != true) {
        return None;
    }
    dig(data, &status.done_field).as_bool()
}

/// 按 `a.b.c` 取嵌套字段；缺任何一段都得到 `Null`。
pub(super) fn dig<'a>(v: &'a Value, path: &str) -> &'a Value {
    let mut cur = v;
    for part in path.split('.') {
        cur = &cur[part];
    }
    cur
}

/// 回执字段「有值」：布尔 true，或者带回了具体数值（上游是一次签到的额度）。
pub(super) fn receipt_ok(data: &Value, field: &str) -> bool {
    matches!(dig(data, field), Value::Bool(true) | Value::Number(_))
}

pub(super) fn site_message(v: &Value) -> String {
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
    if expected_account.is_some() && got.is_empty() {
        return Receipt::Unconfirmed {
            detail: "登录回执缺少账号标识，无法核对签到账号".into(),
        };
    }
    if dig(&body["data"], receipt_field) == true {
        return Receipt::CheckedIn {
            receipt: format!("回执字段 {receipt_field} 已返回（官网提示：{receipt_text}）"),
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
        detail: format!("站点只返回登录成功（回执字段 {receipt_field} 没有值），没有签到回执"),
    }
}

pub fn receipt_to_outcome(receipt: Receipt) -> CheckinOutcome {
    match receipt {
        Receipt::CheckedIn { receipt } => CheckinOutcome::CheckedIn { receipt },
        Receipt::AlreadyCheckedIn { evidence } => CheckinOutcome::AlreadyCheckedIn { evidence },
        Receipt::Unconfirmed { detail } => CheckinOutcome::Unconfirmed { detail },
        Receipt::AccountMismatch { .. } => CheckinOutcome::NeedsAuth {
            reason: "登录得到的账号与绑定账号不一致".into(),
        },
        // 登录已经发出去了，站点给的是否定的回答：落定这一天，不再重复登录
        Receipt::Rejected { detail } => CheckinOutcome::Refused { detail },
    }
}

/// 站点用户对象里的账号标识：数字与字符串两种写法都接受。
pub(super) fn account_id_of(data: &Value, field: &str) -> String {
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
