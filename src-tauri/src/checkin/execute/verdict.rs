use super::*;

/// 上一次提交之后进程退出了。状态接口只能回答「今天」，所以隔了业务日的悬案
/// 没法靠它了结，直接标「待核实」。
pub(super) fn verify_unresolved(
    tpl: &SiteTemplate,
    conn: &SiteConnection,
    biz: &BizKey,
    entry: &DayEntry,
    today: &str,
    data_dir: &Path,
) -> CheckinOutcome {
    let pending = format!(
        "{}的签到动作已提交但没有拿到回执，未重复提交，请到站点核对",
        entry.trigger
    );
    if tpl.action.status_query().is_none() || biz.day != today {
        return CheckinOutcome::NeedsVerification { detail: pending };
    }
    let input = RunInput {
        tpl,
        conn,
        profile_dir: browser::profile_dir(data_dir, &conn.id),
        headless: !browser::headed_override(),
        button_timeout: super::super::adapter::e2e_button_timeout(),
    };
    let Ok(mut browser) = Browser::open(&adapter::launch_options(&input)) else {
        return CheckinOutcome::NeedsVerification {
            detail: format!("{pending}；无法启动浏览器回查"),
        };
    };
    let verdict = adapter::verify_status(&mut browser, &input);
    browser.close();
    adapter::unknown_after_status(pending, verdict)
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
