use super::*;
use crate::daily::agent::{self, Evidence};

pub(super) fn read(
    flow: &mut Flow,
    session: &str,
    uid: &str,
    balance: &mut crate::readings::BalanceReading,
) -> Evidence {
    let Ok(v) = flow.eval(session, &js_fetch("GET", agent::PATH), API_TIMEOUT) else {
        return Evidence::Unknown;
    };
    if v["status"] != 200 {
        return Evidence::Unknown;
    }
    agent::evidence(&v["body"], uid, chrono::Utc::now().timestamp(), balance)
}

pub(crate) fn binding_evidence(flow: &mut Flow, session: &str, uid: &str) -> CheckinOutcome {
    match read(flow, session, uid, &mut Default::default()) {
        Evidence::Paid { usd, .. } => CheckinOutcome::AlreadyCheckedIn {
            evidence: format!("今日签到到账 USD {usd}，已核实流水"),
        },
        _ => CheckinOutcome::Unconfirmed {
            detail: agent::PENDING.into(),
        },
    }
}

// 登录回执只证明登录，余额也可能受消费、充值影响。只用同账号当天的流水认定到账。
pub(super) fn after_login(
    flow: &mut Flow,
    main: &str,
    input: &RunInput,
    obs: &mut RunObs,
    started: i64,
    step: RunStep,
) -> RunStep {
    if !matches!(
        step,
        RunStep::Done(
            CheckinOutcome::CheckedIn { .. }
                | CheckinOutcome::AlreadyCheckedIn { .. }
                | CheckinOutcome::Unconfirmed { .. }
        ) | RunStep::Unknown { .. }
    ) {
        return step;
    }
    if let SelfProbe::LoggedIn(data) = probe_self(flow, main, input) {
        if account_id_of(&data, &input.tpl.identity_id) != input.conn.account_id {
            return RunStep::Done(CheckinOutcome::NeedsAuth {
                reason: "重登后的账号与绑定账号不一致，未读取奖励".into(),
            });
        }
        obs.balance.record_after(balance_of(input.tpl, &data));
        if let Evidence::Paid { at, .. } =
            read(flow, main, &input.conn.account_id, &mut obs.balance)
        {
            return RunStep::Done(if at >= started {
                CheckinOutcome::CheckedIn {
                    receipt: agent::CONFIRMED.into(),
                }
            } else {
                CheckinOutcome::AlreadyCheckedIn {
                    evidence: agent::CONFIRMED.into(),
                }
            });
        }
    }
    match step {
        RunStep::Done(_) => RunStep::Done(CheckinOutcome::Unconfirmed {
            detail: agent::PENDING.into(),
        }),
        other => other,
    }
}

pub(super) fn preview(browser: &mut Browser, input: &RunInput) -> StatusVerdict {
    let mut flow = Flow::new(&mut browser.cdp, input.tpl, vec![], ua_of(input.conn));
    let unavailable = |detail: &str, auth_lost| StatusVerdict::Unavailable {
        detail: detail.into(),
        auth_lost,
    };
    let Ok(main) = open_page(&mut flow, input, &input.tpl.login_path) else {
        return unavailable("无法打开站点，未查询流水", false);
    };
    match probe_self(&mut flow, &main, input) {
        SelfProbe::LoggedIn(data)
            if account_id_of(&data, &input.tpl.identity_id) == input.conn.account_id =>
        {
            let result = binding_evidence(&mut flow, &main, &input.conn.account_id);
            if result.is_success() {
                StatusVerdict::CheckedIn {
                    evidence: result.detail().into(),
                }
            } else {
                unavailable(agent::PENDING, false)
            }
        }
        SelfProbe::Unsure(_) => unavailable("读取站点账号失败，请稍后重试", false),
        _ => unavailable("当前账号与授权不符或已过期，请重新授权", true),
    }
}
