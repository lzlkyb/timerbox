use super::*;

pub(super) fn handle(state: &Arc<Mutex<MockState>>, req: &Request) -> Option<Response> {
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
        // New API 一族的形状：状态接口公开、签到接口同一个路径 GET 查 POST 签。
        // 探测与「独立签到」用例都按这几条走。
        ("GET", "/api/status") => json(200, status_json(), Vec::new()),
        ("GET", "/console") => html(newapi_console_page()),
        ("GET", "/api/user/checkin") => checkin_status(&mut s, &req.cookies),
        ("POST", "/api/user/checkin") => newapi_checkin(&mut s, &req.cookies),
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
pub(super) fn self_json() -> String {
    format!(
        r#"{{"success":true,"message":"","data":{{"id":{ACCOUNT_ID},"username":"{ACCOUNT_NAME}","display_name":"{ACCOUNT_NAME}"}}}}"#
    )
}

/// `/api/status`：New API 一族公开的状态接口。探测靠它认程序类型与能怎么签到。
pub(super) fn status_json() -> String {
    r#"{"success":true,"data":{"system_name":"MockRouter","version":"v0.9.0",
        "github_oauth":true,"linuxdo_oauth":true,"checkin_enabled":true,
        "quota_per_unit":500000,"turnstile_check":false}}"#
        .into()
}

/// 签到状态：上游把「今天已签到」放在 `data.stats.checked_in_today`。
pub(super) fn checkin_status(
    s: &mut MockState,
    cookies: &HashMap<String, String>,
) -> Option<Response> {
    if !s.logged_in(cookies) {
        return json(
            401,
            r#"{"success":false,"message":"Unauthorized, invalid access token"}"#,
            Vec::new(),
        );
    }
    json(
        200,
        format!(
            r#"{{"success":true,"data":{{"enabled":true,"min_quota":1,"max_quota":10,
                "stats":{{"total_quota":0,"total_checkins":0,"checkin_count":0,"checked_in_today":{}}}}}}}"#,
            s.checked_in_today()
        ),
        Vec::new(),
    )
}

/// 签到动作：成功给 `data.quota_awarded`；今天已经签过是 200 + 顶层 `success:false`。
pub(super) fn newapi_checkin(
    s: &mut MockState,
    cookies: &HashMap<String, String>,
) -> Option<Response> {
    if !s.logged_in(cookies) {
        return json(
            401,
            r#"{"success":false,"message":"Unauthorized, invalid access token"}"#,
            Vec::new(),
        );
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
            r#"{"success":true,"message":"Check-in successful","data":{"quota_awarded":100,"checkin_date":"2026-12-12"},"message_key":"Check-in successful"}"#,
            Vec::new(),
        )
    } else {
        json(
            200,
            r#"{"success":false,"message":"Already checked in today","message_key":"Already checked in today"}"#,
            Vec::new(),
        )
    }
}

/// 登录回调接口：官网前端在这一步把用户对象存进 localStorage，
/// 并在 `checked_in` 为 true 时提示「签到成功」。
pub(super) fn oauth_callback(
    s: &mut MockState,
    query: &HashMap<String, String>,
) -> Option<Response> {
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

pub(super) fn logout(s: &mut MockState, cookies: &HashMap<String, String>) -> Option<Response> {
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

pub(super) fn checkin(s: &mut MockState, cookies: &HashMap<String, String>) -> Option<Response> {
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
