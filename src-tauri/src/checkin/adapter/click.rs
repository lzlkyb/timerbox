use super::*;

/// 独立签到动作：恢复会话 → 回查状态 → 点签到 → 读接口响应 → 再回查。
pub(super) fn click_checkin(
    browser: &mut Browser,
    input: &RunInput,
    before_submit: &mut dyn FnMut() -> Result<(), String>,
    obs: &mut RunObs,
) -> RunStep {
    let Action::Click {
        page,
        button_text,
        action_api,
        receipt_field,
        status,
    } = &input.tpl.action
    else {
        return RunStep::Done(action_mismatch());
    };

    let mut flow = Flow::new(
        &mut browser.cdp,
        input.tpl,
        vec![
            action_api.clone(),
            status.api.clone(),
            input.tpl.self_api.clone(),
        ],
        ua_of(input.conn),
    );
    let main = match open_page(&mut flow, input, page) {
        Ok(s) => s,
        Err(e) => return pre_submit(e),
    };

    // 1) 会话必须还有效
    match probe_self(&mut flow, &main, input) {
        SelfProbe::LoggedIn(data)
            if !input.conn.account_id.is_empty()
                && account_id_of(&data, &input.tpl.identity_id) == input.conn.account_id =>
        {
            obs.balance.record_before(balance_of(input.tpl, &data));
        }
        SelfProbe::LoggedInLocal(data)
            if !input.conn.account_id.is_empty()
                && account_id_of(&data, &input.tpl.identity_id) == input.conn.account_id =>
        {
            // 登录态接口被 WAF 拦住，身份取自 localStorage；这个来源不记余额
        }
        SelfProbe::LoggedOut | SelfProbe::LoggedIn(_) | SelfProbe::LoggedInLocal(_) => {
            return RunStep::Done(CheckinOutcome::NeedsAuth {
                reason: "站点登录已失效或与绑定账号不一致".into(),
            });
        }
        SelfProbe::Unsure(why) => return read_failed(why),
    }
    // 2) 已经签过就不再点。有回查能力的站点，「今天已签」是可以确定知道的。
    let current = flow.eval(&main, &js_fetch("GET", &status.api), API_TIMEOUT);
    let Ok(v) = current else {
        return RunStep::Done(CheckinOutcome::Retryable {
            detail: "无法查询今日状态，未提交".into(),
        });
    };
    match v["status"].as_i64().unwrap_or(0) {
        401 | 403 => {
            return RunStep::Done(CheckinOutcome::NeedsAuth {
                reason: "查询签到状态需重新授权".into(),
            });
        }
        code @ (RATE_LIMITED | 0 | 500..) => {
            obs.retry_after = flow.hit(&status.api).and_then(|hit| hit.retry_after);
            return RunStep::Done(CheckinOutcome::Retryable {
                detail: format!("读取签到状态失败（HTTP {code}），未提交"),
            });
        }
        _ => {}
    }
    match today_state(status, &v) {
        Some(true) => {
            return RunStep::Done(CheckinOutcome::AlreadyCheckedIn {
                evidence: format!("状态回查：{}=true", status.done_field),
            });
        }
        Some(false) => {}
        None if v["status"] == 200
            && v["body"]["success"] == true
            && v["body"]["data"]["enabled"] == false =>
        {
            return RunStep::Done(CheckinOutcome::Skipped {
                reason: "站点未开放签到".into(),
            });
        }
        None => {
            return RunStep::Done(CheckinOutcome::SiteRejected {
                detail: "无法确认今日状态，未提交，请核对站点签到规则".into(),
            });
        }
    }
    // 3) 等按钮 → 登记 → 点
    let point = match flow.locate(
        &main,
        &js_find_clickable(button_text),
        input.button_timeout(),
    ) {
        Ok(Some(p)) => p,
        Ok(None) => {
            return RunStep::Done(CheckinOutcome::SiteRejected {
                detail: format!("页面上没有找到「{button_text}」按钮，站点可能已改版"),
            });
        }
        Err(e) => return pre_submit(e),
    };
    if let Err(e) = before_submit() {
        return RunStep::Done(CheckinOutcome::Retryable {
            detail: format!("登记提交阶段失败: {e}"),
        });
    }
    // 登记已经落盘：点击没有完整发出时不能当成「没提交过」
    if let Err(e) = flow.click_at(&main, point) {
        return RunStep::Unknown {
            detail: format!("点击没有完整发出: {e}"),
        };
    }
    // 4) 等接口响应
    flow.wait_until(Instant::now() + ACTION_TIMEOUT, |f| {
        f.hit_post(action_api).is_some()
            || f.hit_failed_post(action_api)
            || f.obs().blocked.is_some()
            || f.obs().gone
    });
    if let Some(hit) = flow.hit_post(action_api).cloned() {
        if hit.status == RATE_LIMITED {
            // 签到请求被站点限流：站点没有处理它，等一会儿再来，不落定这一天
            obs.retry_after = hit.retry_after;
            return RunStep::Done(CheckinOutcome::Retryable {
                detail: "站点限流了签到请求（HTTP 429），稍后重试".into(),
            });
        }
        let body = match flow.read_body(&hit) {
            Ok(b) => b,
            Err(e) => {
                return RunStep::Unknown {
                    detail: format!("签到回执读取失败: {e}"),
                };
            }
        };
        if !(200..300).contains(&hit.status) || !body["success"].is_boolean() {
            return RunStep::Unknown {
                detail: "签到响应异常".into(),
            };
        }
        if body["success"] != true {
            // 站点先一步记了今天（点击前刚被别的会话签掉、或状态读取的窗口里跨了日切）：
            // 再回查一次状态，签过了就按「今天已签」收尾，不报成失败。
            let now = flow.eval(&main, &js_fetch("GET", &status.api), API_TIMEOUT);
            if now
                .as_ref()
                .is_ok_and(|v| today_state(status, v) == Some(true))
            {
                return RunStep::Done(CheckinOutcome::AlreadyCheckedIn {
                    evidence: format!(
                        "接口拒绝（{}），状态回查：{}=true",
                        site_message(&body["message"]),
                        status.done_field
                    ),
                });
            }
            // 动作已经发出去了，站点给的是否定的回答：落定这一天，不再重复提交
            return RunStep::Done(CheckinOutcome::Refused {
                detail: format!("签到被站点拒绝：{}", site_message(&body["message"])),
            });
        }
        // 签到后的余额：动作接口的响应里带着就有，没有就再读一次登录态接口
        obs.balance.record_after(
            balance_of(input.tpl, &body["data"]).or_else(|| read_balance(&mut flow, &main, input)),
        );
        let claimed = receipt_ok(&body["data"], receipt_field);
        // 接口返回成功不等于额度到账：再回查一次，以状态为准。
        let after = flow.eval(&main, &js_fetch("GET", &status.api), API_TIMEOUT);
        if after
            .as_ref()
            .is_ok_and(|v| today_state(status, v) == Some(true))
        {
            obs.balance.reward = crate::readings::Reward::newapi(&body["data"], receipt_field);
            return RunStep::Done(CheckinOutcome::CheckedIn {
                receipt: if claimed {
                    format!("接口回执 {receipt_field} 已返回，状态回查一致")
                } else {
                    format!("接口返回成功，状态回查 {}=true", status.done_field)
                },
            });
        }
        return RunStep::Done(CheckinOutcome::NeedsVerification {
            detail: "签到接口返回成功，今日状态仍未确认，请到站点核对".into(),
        });
    }
    // 已经尝试点击，越界拦截并不能证明站点未处理提交。
    if let Some(b) = flow.obs().blocked.clone() {
        return RunStep::Unknown {
            detail: format!("签到过程中出现越界导航，已拦截: {b}"),
        };
    }
    if flow.hit_failed_post(action_api) {
        return RunStep::Unknown {
            detail: "站点的签到回执请求失败（没有收到响应）".into(),
        };
    }
    if flow.obs().gone {
        return RunStep::Unknown {
            detail: "浏览器在返回回执前退出".into(),
        };
    }
    RunStep::Unknown {
        detail: format!("等待签到回执超时（{} 秒）", ACTION_TIMEOUT.as_secs()),
    }
}

pub(super) fn action_mismatch() -> CheckinOutcome {
    CheckinOutcome::SiteRejected {
        detail: "模板声明的动作类型与适配器不符".into(),
    }
}

pub(super) fn pre_submit(e: anyhow::Error) -> RunStep {
    // 走到这里动作还没发出，站点那边什么都没发生，可以安全重做。
    RunStep::Done(CheckinOutcome::Retryable {
        detail: e.to_string(),
    })
}

pub(super) fn reload(flow: &mut Flow, session: &str, input: &RunInput) -> Result<()> {
    // Page.navigate 只认完整地址：相对路径会被浏览器直接拒掉，而这条命令
    // 是只发不等的，页面停在原地没人知道，最后表现成「加载超时」。
    flow.navigate(session, &page_url(input, &input.tpl.login_path))?;
    flow.wait_ready(session, NAV_TIMEOUT)
}

pub(super) fn page_url(input: &RunInput, path: &str) -> String {
    // 用绑定时选定的入口（主域名或备用域名）：会话是按域名存的
    format!("{}{}", input.tpl.origin_for(&input.conn.origin), path)
}

/// 读登录态没有结论（限流、站点出错、请求没发出去）。这不是「没登录」，
/// 是提交之前的临时故障：可以安全重做。
pub(super) fn read_failed(why: String) -> RunStep {
    RunStep::Done(CheckinOutcome::Retryable {
        detail: format!("读取站点登录态失败（{why}），稍后重试"),
    })
}
