use super::*;

pub(super) fn scheduled(status: StatusVerdict) -> RunStep {
    RunStep::Done(match status {
        StatusVerdict::CheckedIn { .. } => CheckinOutcome::AlreadyCheckedIn {
            evidence: "站点已确认今日签到，本机只读核对".into(),
        },
        StatusVerdict::NotCheckedIn => CheckinOutcome::UserActionRequired {
            detail: "今日尚未签到，请在任务卡点「去签到并核对」，在站内完成验证".into(),
        },
        StatusVerdict::Unavailable {
            auth_lost: true,
            detail,
        } => CheckinOutcome::NeedsAuth { reason: detail },
        StatusVerdict::Unavailable { detail, .. } => CheckinOutcome::Retryable { detail },
    })
}

/// 由用户主动打开，只有该账号的浏览器占用锁，等待期间其他任务仍可调度。
pub fn assist(input: &RunInput) -> Result<String, String> {
    if !input.tpl.assisted() || input.headless {
        return Err("仅支持本机人工签到核对".into());
    }
    let mut browser = Browser::open(&launch_options(input)).map_err(|_| "无法启动浏览器")?;
    let result = wait_for_confirmation(&mut browser, input);
    browser.close();
    result
}

fn wait_for_confirmation(browser: &mut Browser, input: &RunInput) -> Result<String, String> {
    let status = input.tpl.action.status_query().ok_or("缺少状态查询")?;
    with_bound_session(browser, input, |flow, session| {
        let day = chrono::Local::now().date_naive();
        let deadline = Instant::now() + Duration::from_secs(180);
        loop {
            let response = flow
                .eval(session, &js_fetch("GET", &status.api), API_TIMEOUT)
                .map_err(|_| "未能读取今日状态，请稍后重新核对")?;
            let signed = today_state(status, &response).ok_or("未能核实今日签到，请到站内确认")?;
            if chrono::Local::now().date_naive() != day {
                return Err("日期已切换，请重新核对".into());
            }
            if signed {
                // 窗口交给用户后可能切换了账号，不能将另一账号的结果记入当前任务。
                return match probe_self(flow, session, input) {
                    SelfProbe::LoggedIn(data) | SelfProbe::LoggedInLocal(data)
                        if account_id_of(&data, &input.tpl.identity_id)
                            == input.conn.account_id =>
                    {
                        Ok("站点已确认当前账号今日签到".into())
                    }
                    _ => Err("无法确认当前账号，请重新授权".into()),
                };
            }
            if Instant::now() >= deadline {
                return Err("等待超过 3 分钟，暂未确认签到，请稍后重新核对".into());
            }
            flow.wait_until(deadline.min(Instant::now() + Duration::from_secs(8)), |f| {
                f.obs().gone || f.obs().blocked.is_some()
            });
            if flow.obs().gone || flow.obs().blocked.is_some() {
                return Err("签到页面已关闭或离开站点，请稍后重新核对".into());
            }
        }
    })
}
