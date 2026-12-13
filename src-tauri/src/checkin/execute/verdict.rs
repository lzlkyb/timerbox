use super::*;

/// 动作已发出但没有回执。有回查能力就先回查，查不到才标「待核实」。
pub(super) fn resolve_unknown(input: &RunInput, detail: String) -> CheckinOutcome {
    if input.tpl.action.status_query().is_none() {
        return CheckinOutcome::NeedsVerification {
            detail: format!("{detail}；登录已经发出，本次不会重复提交，请到站点核对"),
        };
    }
    let Ok(mut browser) = Browser::open(&adapter::launch_options(input)) else {
        return CheckinOutcome::NeedsVerification {
            detail: format!("{detail}；无法启动浏览器回查"),
        };
    };
    let verdict = adapter::verify_status(&mut browser, input);
    browser.close();
    unknown_after_status(detail, verdict)
}

/// 把状态回查的结论换算成签到结论（用在「动作已发出但没有回执」之后）。
pub(super) fn unknown_after_status(detail: String, verdict: StatusVerdict) -> CheckinOutcome {
    match verdict {
        StatusVerdict::CheckedIn { evidence } => CheckinOutcome::CheckedIn { receipt: evidence },
        // 回查说没签成，说明那次提交没有生效：可以安全重做
        StatusVerdict::NotCheckedIn => CheckinOutcome::Retryable {
            detail: format!("{detail}；状态回查显示尚未签到，稍后重试"),
        },
        StatusVerdict::Unavailable {
            detail: d,
            auth_lost: true,
        } => CheckinOutcome::NeedsAuth {
            reason: format!("站点登录已失效（{d}）"),
        },
        StatusVerdict::Unavailable { detail: d, .. } => CheckinOutcome::NeedsVerification {
            detail: format!("{detail}；回查失败：{d}"),
        },
    }
}

/// 上一次提交之后进程退出了。状态接口只能回答「今天」，所以隔了业务日的悬案
/// 没法靠它了结，直接标「待核实」。
pub(super) fn verify_unresolved(
    tpl: &SiteTemplate,
    conn: &SiteConnection,
    biz: &BizKey,
    entry: &DayEntry,
    today: &str,
    data_dir: &Path,
) -> UnresolvedVerdict {
    let pending = format!(
        "{}的登录已提交但没有拿到回执，未重复提交，请到站点核对",
        entry.trigger
    );
    if tpl.action.status_query().is_none() || biz.day != today {
        return UnresolvedVerdict::Settled(CheckinOutcome::NeedsVerification { detail: pending });
    }
    let input = RunInput {
        tpl,
        conn,
        profile_dir: browser::profile_dir(data_dir, &conn.id),
        headless: !browser::headed_override(),
        button_timeout: super::super::adapter::e2e_button_timeout(),
    };
    let Ok(mut browser) = Browser::open(&adapter::launch_options(&input)) else {
        return UnresolvedVerdict::Settled(CheckinOutcome::NeedsVerification {
            detail: format!("{pending}；无法启动浏览器回查"),
        });
    };
    let verdict = adapter::verify_status(&mut browser, &input);
    browser.close();
    match verdict {
        StatusVerdict::NotCheckedIn => UnresolvedVerdict::NotCheckedIn,
        other => UnresolvedVerdict::Settled(unknown_after_status(pending, other)),
    }
}

/// 登记里「同一个计划实例」这一标记的文字。与 [`ledger::claim`] 保持一致。
pub(super) const SAME_INSTANCE: &str = "同一计划实例";

pub(super) fn skip_reason(outcome: Option<&CheckinOutcome>, trigger: &str) -> String {
    match (outcome.map(|o| o.label()), trigger) {
        // 首次绑定写下的登记没有触发方式
        (Some(label), "") => format!("今天已处理过（{label}），不重复提交"),
        (Some(label), trigger) if trigger == SAME_INSTANCE => {
            format!("同一个计划实例已经执行过（{label}），不重复提交")
        }
        (Some(label), trigger) => {
            format!("今天已处理过（{trigger}：{label}），不重复提交")
        }
        (None, trigger) => format!("同一个计划实例已经执行过（{trigger}）"),
    }
}
