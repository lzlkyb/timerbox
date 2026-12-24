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
            // 用单调递增的计数，不用列表长度：用过的 state 会被移除，
            // 长度会回到 0，下一次签发的又撞上旧编号。
            s.states_issued += 1;
            let issued = format!("st{}", s.states_issued);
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
        ("GET", "/console/personal") => {
            html(newapi_console_page().replace("立即签到", "Check in now"))
        }
        ("GET", "/api/user/checkin") => checkin_status(&mut s, &req.cookies),
        ("POST", "/api/user/checkin") => newapi_checkin(&mut s, &req.cookies),
        ("GET", "/api/log/self") => {
            if !s.logged_in(&req.cookies) {
                return json(401, r#"{"success":false}"#, Vec::new());
            }
            let mut items = Vec::new();
            let reward_visible = s.checked_in_today()
                && !s.hide_reward
                && if s.reward_lag_left > 0 {
                    s.reward_lag_left -= 1;
                    false
                } else {
                    true
                };
            if reward_visible {
                items.push(serde_json::json!({"user_id":ACCOUNT_ID,"type":4,"created_at":chrono::Utc::now().timestamp(),"content":"每日签到成功，增加额度 $8.00 额度"}));
            }
            json(
                200,
                serde_json::json!({"success":true,"data":{"items":items}}).to_string(),
                Vec::new(),
            )
        }
        ("GET", "/api/user/self") => {
            if s.waf_self {
                // 阿里云 WAF 的滑块挑战页：HTTP 200、text/html、不是 JSON。
                return html(
                    r#"<!doctype html><html><head><title>aliyun_waf</title></head><body>
<script>var aliyun_waf_aa = 1; /* 滑块验证挑战页，不含 arg1 */</script>
<div id="nocaptcha"></div></body></html>"#
                        .into(),
                );
            }
            if s.logged_in(&req.cookies) {
                json(
                    200,
                    self_json(if s.checked_in_today() { 2080 } else { 2000 }),
                    Vec::new(),
                )
            } else {
                json(401, r#"{"message":"未登录","success":false}"#, Vec::new())
            }
        }
        ("POST", "/api/checkin") => checkin(&mut s, &req.cookies),
        ("GET", "/api/checkin/status") => {
            if !s.logged_in(&req.cookies) {
                return json(401, r#"{"message":"未登录","success":false}"#, Vec::new());
            }
            if s.missing_status {
                return json(200, r#"{"success":true,"data":{}}"#, Vec::new());
            }
            json(
                200,
                format!(
                    r#"{{"success":true,"data":{{"checked_in":{},"day":{}}}}}"#,
                    s.checked_in_today() && !(s.stale_after_submit && s.checkin_calls > 0),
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
pub(super) fn self_json(quota: u64) -> String {
    format!(
        r#"{{"success":true,"message":"","data":{{"id":{ACCOUNT_ID},"quota":{quota},"username":"{ACCOUNT_NAME}","display_name":"{ACCOUNT_NAME}"}}}}"#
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
    // `DropAfterApi` 必须**对每一次尝试都断开**，不能被一次消费掉：
    // Chromium 对被 RST 的请求会重试（实测 POST 也会），若只丢一次，
    // 第二次就拿到正常回执，「回执丢失」这个场景根本没发生 —— 用例会以
    // 「接口返回成功」收尾，与它要验证的分支完全无关。
    match s.fail {
        FailMode::DropAfterApi => return None,
        FailMode::Api500 => {
            s.take_fail();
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
    let state = query.get("state").cloned().unwrap_or_default();
    let issued = s.issued_states.contains(&state);

    // 已经用过的 state 再来一次：浏览器自己重试了这次 GET（Chrome 对
    // 「连接被重置且没收到任何响应字节」的幂等 GET 会静默重试）。`DropAfterApi`
    // 正是这个场景。state 是一次性的，第二次本来会判 `state is invalid`，
    // 于是「回执丢失」被伪装成「站点拒绝登录」。这个用例要验证的是
    // 「站点处理完了、本机没拿到回执」，重试必须拿到同样的断开。
    if !issued {
        if s.consumed_states.contains(&state) && s.fail == FailMode::DropAfterApi {
            return None;
        }
        return json(
            200,
            r#"{"success":false,"message":"state is invalid"}"#,
            Vec::new(),
        );
    }
    s.issued_states.retain(|x| *x != state);
    s.consumed_states.push(state);

    let (grant, sid) = s.login();
    // `DropAfterApi` 必须**对每一次尝试都断开**，不能被一次消费掉：
    // Chromium 对被 RST 的请求会重试（实测 POST 也会），若只丢一次，
    // 第二次就拿到正常回执，「回执丢失」这个场景根本没发生 —— 用例会以
    // 「接口返回成功」收尾，与它要验证的分支完全无关。
    match s.fail {
        FailMode::DropAfterApi => return None,
        FailMode::Api500 => {
            s.take_fail();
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
    // `DropAfterApi` 必须**对每一次尝试都断开**，不能被一次消费掉：
    // Chromium 对被 RST 的请求会重试（实测 POST 也会），若只丢一次，
    // 第二次就拿到正常回执，「回执丢失」这个场景根本没发生 —— 用例会以
    // 「接口返回成功」收尾，与它要验证的分支完全无关。
    match s.fail {
        FailMode::DropAfterApi => return None,
        FailMode::Api500 => {
            s.take_fail();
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
