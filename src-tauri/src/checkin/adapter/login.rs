use super::*;

/// 登录触发签到：退出站点会话 → 重新登录 → 读登录回调的响应。
pub(super) fn relogin(
    browser: &mut Browser,
    input: &RunInput,
    before_submit: &mut dyn FnMut() -> Result<(), String>,
    obs: &mut RunObs,
) -> RunStep {
    let Action::Relogin { .. } = &input.tpl.action else {
        return RunStep::Done(action_mismatch());
    };
    let Some(method) = input.tpl.method(&input.conn.login_method) else {
        return RunStep::Done(CheckinOutcome::SiteRejected {
            detail: format!(
                "模板 {} 不提供登录方式 {}",
                input.tpl.id, input.conn.login_method
            ),
        });
    };

    let mut flow = Flow::new(
        &mut browser.cdp,
        input.tpl,
        vec![method.callback_api.clone(), input.tpl.self_api.clone()],
        ua_of(input.conn),
    );
    let main = match open_page(&mut flow, input, &input.tpl.login_path) {
        Ok(s) => s,
        Err(e) => return pre_submit(e),
    };

    // 1) 仍是登录态：先走官网的退出动作。FAQ 写的是「退出后重新登录才会到账」，
    //    只在本地清掉会话而不通知站点，不算是官网意义上的退出。
    match probe_self(&mut flow, &main, input) {
        SelfProbe::LoggedIn(data) => {
            obs.balance.before = balance_of(input.tpl, &data);
            let status = flow
                .eval(&main, &js_fetch("GET", &input.tpl.logout_api), API_TIMEOUT)
                .ok()
                .and_then(|v| v["status"].as_i64())
                .unwrap_or(0);
            // 4xx 也算退完了：会话本来就已经失效。请求没发出去或站点出错才需要重来。
            if status == 0 || status >= 500 {
                return RunStep::Done(CheckinOutcome::Retryable {
                    detail: format!("站点退出未完成（HTTP {status}）"),
                });
            }
            let _ = flow.eval(
                &main,
                &js_clear_keys(&input.tpl.logout_clear_keys),
                API_TIMEOUT,
            );
            // 重新加载登录页：页面内存里还是登录态，登录表单未必渲染出来
            if let Err(e) = reload(&mut flow, &main, input) {
                return pre_submit(e);
            }
        }
        SelfProbe::LoggedOut => {}
        SelfProbe::Unsure(why) => return read_failed(why),
    }

    // 2) 等登录入口出现
    let point = match flow.locate(
        &main,
        &js_find_clickable(&method.button_text),
        input.button_timeout(),
    ) {
        Ok(Some(p)) => p,
        Ok(None) => {
            return RunStep::Done(CheckinOutcome::SiteRejected {
                detail: format!("登录页上没有找到「{}」入口，站点可能已改版", method.label),
            });
        }
        Err(e) => return pre_submit(e),
    };

    // 3) 先登记提交阶段，再点下去
    if let Err(e) = before_submit() {
        return RunStep::Done(CheckinOutcome::Retryable {
            detail: format!("登记提交阶段失败: {e}"),
        });
    }
    // 点击之后「有没有事情发生」的基准：开过几个窗口、主页面提交过几次。
    // 必须在点下去**之前**取：发点击的那几条命令在等响应时就会把途中到达的
    // 事件交给流程处理，窗口和跳转的计数在 `click_at` 返回前可能已经变了。
    // 事后再取，基准里就混进了这次点击自己的效果，下面「什么都没发生」的判断
    // 会把「窗口开出来了但没回调」也判成可以重来 —— 等于再登录一次。
    let mark = (flow.popups_opened(), flow.commits(&main));
    // 登记已经落盘：点击没有完整发出时不能当成「没提交过」
    if let Err(e) = flow.click_at(&main, point) {
        return RunStep::Unknown {
            detail: format!("点击没有完整发出: {e}"),
        };
    }
    let clicked_at = Instant::now();

    // 4) 等站点回执
    let grace = Duration::from_secs(Action::CONSENT_GRACE_SECS);
    flow.wait_until(Instant::now() + LOGIN_TIMEOUT, |f| {
        f.hit(&method.callback_api).is_some()
            || f.hit_failed(&method.callback_api)
            || f.obs().interactive.is_some()
            || f.obs().blocked.is_some()
            || f.obs().gone
            || f.consent_age().is_some_and(|a| a >= grace)
            // 点了之后彻底没动静：窗口没开、页面没跳。用户手势的有效期只有几秒，
            // 过了这个点窗口不可能再打开，继续等只会让用户干等 90 秒。
            // 只在这两件事都没发生时提前收手 —— 有一处动过就说明流程真的在走，
            // 照旧等满 LOGIN_TIMEOUT，免得把「慢」误判成「被拦」。
            || (clicked_at.elapsed() >= LOGIN_NO_ACTIVITY_GRACE
                && f.popups_opened() == mark.0
                && f.commits(&main) == mark.1)
    });
    let step = settle_after_login(&mut flow, input, method, &main, mark, obs);
    log::info!("重登流程结束: {}", flow.diagnostics());
    step
}

pub(super) fn settle_after_login(
    flow: &mut Flow,
    input: &RunInput,
    method: &LoginMethod,
    main: &str,
    mark: (u32, u32),
    obs: &mut RunObs,
) -> RunStep {
    if let Some(hit) = flow.hit(&method.callback_api).cloned() {
        if hit.status == RATE_LIMITED {
            // 登录请求被站点限流：那边什么都没做，等一会儿再来，不落定这一天
            obs.retry_after = hit.retry_after;
            return RunStep::Done(CheckinOutcome::Retryable {
                detail: "站点限流了登录请求（HTTP 429），稍后重试".into(),
            });
        }
        if hit.status != 200 {
            return RunStep::Unknown {
                detail: format!("登录回执异常（HTTP {}）", hit.status),
            };
        }
        let body = match flow.read_body(&hit) {
            Ok(b) => b,
            Err(e) => {
                return RunStep::Unknown {
                    detail: format!("站点回执读取失败: {e}"),
                };
            }
        };
        flow.close_popups();
        // 回执里带着用户对象就有余额；没有的话再读一次登录态接口
        obs.balance.after =
            balance_of(input.tpl, &body["data"]).or_else(|| read_balance(&mut *flow, main, input));
        return RunStep::Done(receipt_to_outcome(classify_login_receipt(
            input.tpl,
            &body,
            Some(&input.conn.account_id),
        )));
    }
    if let Some(it) = flow.obs().interactive.clone() {
        // 提供方没有放行，站点那边没有发生登录 —— 这是确定的结论，不是「结果不明」
        return RunStep::Done(CheckinOutcome::NeedsAuth {
            reason: format!(
                "{} 要求登录或额外验证（{}{}）",
                method.label, it.host, it.path
            ),
        });
    }
    // 走到这里说明登录回调接口从未被调用：站点那边没有发生登录，结果并不「不明」。
    // 越界导航是确定性的（模板过期，或页面被篡改），记站点异常，不落定业务日。
    if let Some(b) = flow.obs().blocked.clone() {
        return RunStep::Done(CheckinOutcome::SiteRejected {
            detail: format!("登录过程中出现越界导航，已拦截: {b}"),
        });
    }
    if flow
        .consent_age()
        .is_some_and(|a| a >= Duration::from_secs(Action::CONSENT_GRACE_SECS))
    {
        return RunStep::Done(CheckinOutcome::NeedsAuth {
            reason: format!("{} 停在授权确认页，需要人工同意", method.label),
        });
    }
    if flow.hit_failed(&method.callback_api) {
        // 请求发出去了但没拿到响应：站点那边可能已经处理，结果不明
        return RunStep::Unknown {
            detail: "站点的登录回执请求失败（没有收到响应）".into(),
        };
    }
    if flow.obs().gone {
        return RunStep::Unknown {
            detail: "浏览器在返回回执前退出".into(),
        };
    }
    // 没开出登录窗口、主页面没跳转、回调接口也没被请求过：站点和授权来源
    // 都没收到任何东西，这次点击什么都没发生。常见原因是页面取 state 太慢，
    // 过了浏览器认定的「用户手势」有效期，窗口被弹窗拦截器拦下。
    // 这是可以安全重做的，不该标成「结果不明」而占住这一天。
    // 三个条件缺一不可：只要有一处动过，就回到下面保守的「结果不明」。
    if flow.popups_opened() == mark.0 && flow.commits(main) == mark.1 {
        return RunStep::Done(CheckinOutcome::Retryable {
            detail: format!(
                "点击「{}」之后没有打开登录窗口（可能被浏览器拦截），站点没有收到登录请求",
                method.label
            ),
        });
    }
    RunStep::Unknown {
        detail: format!("等待登录回执超时（{} 秒）", LOGIN_TIMEOUT.as_secs()),
    }
}
