use super::*;
use crate::daily::agent::{self, Evidence};

/// 登录回调后流水落账有秒级延迟（2026-12-24 实测今日签到流水比登录回执晚约 2 秒，
/// 高负载时会更久）。只读一次会把已到账误判成「待确认」并锁死当天，因此未拿到 Paid 时
/// 按此间隔退避重读，总等待约 15 秒，比原来的 6 秒窗口更能接住慢落账。
/// 测试里缩短间隔，避免拖慢套件。
const LEDGER_RETRY_PLAN_MS: [u64; 6] = [800, 1_200, 1_800, 2_400, 3_200, 4_800];
#[cfg(not(test))]
const LEDGER_RETRY_MS: [u64; 6] = LEDGER_RETRY_PLAN_MS;
#[cfg(test)]
const LEDGER_RETRY_MS: [u64; 6] = [1, 1, 1, 1, 1, 1];

/// 首次读取后，只要还没拿到 [`Evidence::Paid`] 就按 `retries` 退避重读。
fn evidence_with_retry(mut read_once: impl FnMut() -> Evidence, retries: &[u64]) -> Evidence {
    let mut result = read_once();
    for delay in retries {
        if matches!(result, Evidence::Paid { .. }) {
            break;
        }
        std::thread::sleep(Duration::from_millis(*delay));
        result = read_once();
    }
    result
}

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
    let mut balance = crate::readings::BalanceReading::default();
    match evidence_with_retry(|| read(flow, session, uid, &mut balance), &LEDGER_RETRY_MS) {
        Evidence::Paid { usd, .. } => CheckinOutcome::AlreadyCheckedIn {
            evidence: format!("今日签到到账 USD {usd:.2}，已核实流水"),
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
    // 登录态接口正常时，余额与账号都以它为准；被 WAF 拦成 HTML 时，账号用
    // 页面 localStorage 的用户对象核对（那个对象的 quota 不可信，不记余额）；
    // 连它也读不到时仍读一次流水兜底 —— 流水逐条比对 user_id，别的账号的记录
    // 不会被算成这个账号的到账。
    let probe = probe_self(flow, main, input);
    let can_audit = match &probe {
        SelfProbe::LoggedIn(data) => {
            if account_id_of(data, &input.tpl.identity_id) != input.conn.account_id {
                return RunStep::Done(CheckinOutcome::NeedsAuth {
                    reason: "重登后的账号与绑定账号不一致，未读取奖励".into(),
                });
            }
            obs.balance.record_after(balance_of(input.tpl, data));
            obs.balance.used_quota = data["used_quota"].as_u64();
            true
        }
        SelfProbe::LoggedInLocal(data) => {
            if account_id_of(data, &input.tpl.identity_id) != input.conn.account_id {
                return RunStep::Done(CheckinOutcome::NeedsAuth {
                    reason: "重登后的账号与绑定账号不一致，未读取奖励".into(),
                });
            }
            true
        }
        SelfProbe::LoggedOut => false,
        SelfProbe::Unsure(_) => true,
    };
    if can_audit
        && let Evidence::Paid { at, .. } = evidence_with_retry(
            || read(flow, main, &input.conn.account_id, &mut obs.balance),
            &LEDGER_RETRY_MS,
        )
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
        SelfProbe::LoggedIn(data) | SelfProbe::LoggedInLocal(data)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ledger_evidence_retries_until_paid() {
        // 2026-12-24 实测：登录回调后第一次读流水为空，约 2 秒后流水才落账。
        let mut calls = 0;
        let result = evidence_with_retry(
            || {
                calls += 1;
                if calls < 2 {
                    Evidence::Missing
                } else {
                    Evidence::Paid { at: 100, usd: 25.0 }
                }
            },
            &[0, 0, 0, 0],
        );
        assert_eq!(result, Evidence::Paid { at: 100, usd: 25.0 });
        assert_eq!(calls, 2, "拿到到账后应立即停止重读");
    }

    #[test]
    fn ledger_evidence_retries_unknown_and_skips_retry_when_paid_first() {
        let mut calls = 0;
        let paid = evidence_with_retry(
            || {
                calls += 1;
                Evidence::Paid { at: 1, usd: 1.0 }
            },
            &[0, 0],
        );
        assert!(matches!(paid, Evidence::Paid { .. }));
        assert_eq!(calls, 1, "首次即到账不应多读");

        let mut calls = 0;
        let result = evidence_with_retry(
            || {
                calls += 1;
                if calls == 1 {
                    Evidence::Unknown
                } else {
                    Evidence::Paid { at: 2, usd: 2.0 }
                }
            },
            &[0, 0],
        );
        assert!(matches!(result, Evidence::Paid { .. }));
        assert_eq!(calls, 2, "接口暂时失败也应重读");
    }

    #[test]
    fn ledger_evidence_gives_up_after_all_retries() {
        let mut calls = 0;
        let result = evidence_with_retry(
            || {
                calls += 1;
                Evidence::Missing
            },
            &[0, 0, 0, 0],
        );
        assert_eq!(result, Evidence::Missing);
        assert_eq!(calls, 5, "首次读取 + 4 次重读");
    }

    /// 落账延迟窗口要够宽：给到约 15 秒（原来只等 6 秒，慢一点就落成待确认）。
    #[test]
    fn ledger_retry_window_is_wide_enough_for_slow_posting() {
        let total: u64 = LEDGER_RETRY_PLAN_MS.iter().sum();
        assert!(
            total >= 14_000,
            "流水落账重试窗口应至少约 14 秒，实际 {total}ms"
        );
        assert!(LEDGER_RETRY_PLAN_MS.len() >= 5, "重读次数不应少于 5 次");
    }
}
