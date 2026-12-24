//! 站点健康度：从运行账本反推「这个站点的签到方式现在还成不成立」。
//!
//! 模板清单里的 `status` 只说明「有没有实测过」，它没法自己变。真正会变的是
//! 运行结果：站点改版后，模板照样在，失败却会一天天累积。所以每次列模板时
//! 用账本里的结论覆盖一次：
//!
//! | 账本里看到的 | 结论 |
//! | --- | --- |
//! | 最近 30 天内有成功 | 已验证 |
//! | 有过成功，但最后一次在 30 天之外 | 可能已失效 |
//! | 从没成功过，且最近 3 条结论都是硬失败 | 已失效 |
//! | 其余（没跑过、只有网络类失败、结果待核实） | 待验证 |
//!
//! 「硬失败」只算站点明确拒绝、需要重新授权、站点异常这几种 —— 网络抖动、
//! 限流、结果待核实都不能拿来判定站点坏了，否则一次断网就能把模板标成失效。

use crate::checkin::ledger::Ledger;
use crate::checkin::registry::SiteTemplateView;
use crate::checkin::result::CheckinOutcome;
use crate::checkin::template::SiteStatus;
use chrono::NaiveDate;
use std::collections::BTreeMap;

/// 最近多少天内有过成功，才算这个模板还新鲜。
///
/// 取 30 天：日签任务一天一条，连续一个月没成功基本可以认为路径断了；
/// 取太短会把「偶尔跳过几天」的站点误判成失效。
const FRESH_DAYS: i64 = 30;

/// 连续多少条硬失败可以判定模板失效。
///
/// 取 3：第一次失败可能是站点临时调整，第三次还拒绝就不是偶然了。
const BROKEN_STREAK: usize = 3;

/// 一条结论对站点健康度的意义。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Grade {
    /// 站点明确拒绝、需要重新授权、站点异常
    Hard,
    /// 网络、限流、结果待核实、去重跳过：说明不了站点坏没坏
    Soft,
    /// 签到成功 / 已签到（复用 `CheckinOutcome::is_success`，口径与通知一致）
    Success,
}

fn grade(outcome: &CheckinOutcome) -> Grade {
    if outcome.is_success() {
        return Grade::Success;
    }
    match outcome {
        CheckinOutcome::NeedsAuth { .. }
        | CheckinOutcome::SiteRejected { .. }
        | CheckinOutcome::Refused { .. } => Grade::Hard,
        // 其余（限流、超时、待核实、已跳过）都说明不了站点坏没坏。
        // 用兜底而不是逐个列举：将来新增的结论默认落到「不判定」才是安全的。
        _ => Grade::Soft,
    }
}

/// 某个站点在账本里的状态。
///
/// 账本按 `站点|账号|条目|日` 存，同一个站点同一天可能有多条（多账号）。
/// 一天里只要有一个账号成功，这一天就算成功 —— 站点没坏，是某个账号的问题。
pub fn status_of(ledger: &Ledger, site: &str, today: &str) -> SiteStatus {
    // 日 -> 当天最好的结论
    let mut by_day: BTreeMap<&str, Grade> = BTreeMap::new();
    for (key, entry) in &ledger.days {
        let mut parts = key.split('|');
        let (Some(s), Some(_account), Some(_item), Some(day)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if s != site {
            continue;
        }
        let Some(outcome) = entry.outcome.as_ref() else {
            continue;
        };
        let g = grade(outcome);
        by_day
            .entry(day)
            .and_modify(|best| *best = (*best).max(g))
            .or_insert(g);
    }
    if by_day.is_empty() {
        return SiteStatus::Pending;
    }

    // 从新到旧
    let mut days: Vec<(&str, Grade)> = by_day.into_iter().collect();
    days.reverse();

    // 有没有成功过：有就按「最近一次成功有多久」定
    if let Some((day, _)) = days.iter().find(|(_, g)| *g == Grade::Success) {
        return if days_since(day, today) <= FRESH_DAYS {
            SiteStatus::Verified
        } else {
            SiteStatus::Stale
        };
    }

    // 没成功过：只有连续硬失败才算站点失效
    if days.len() >= BROKEN_STREAK
        && days
            .iter()
            .take(BROKEN_STREAK)
            .all(|(_, g)| *g == Grade::Hard)
    {
        return SiteStatus::Broken;
    }
    SiteStatus::Pending
}

/// `today - day` 的天数。日期写坏时按 0 处理（当作新鲜），宁可少报失效。
fn days_since(day: &str, today: &str) -> i64 {
    let parse = |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok();
    match (parse(day), parse(today)) {
        (Some(d), Some(t)) => (t - d).num_days().max(0),
        _ => 0,
    }
}

/// 用账本覆盖模板清单里的静态状态。
///
/// 账本只有「更新」的语义：没有记录时不要拿 `Pending` 去盖掉人工声明的
/// `verified`（那会把已经验收过、只是最近没跑的任务标成未验证）。
pub fn apply(views: Vec<SiteTemplateView>, ledger: &Ledger, today: &str) -> Vec<SiteTemplateView> {
    views
        .into_iter()
        .map(|mut v| {
            let derived = status_of(ledger, &v.template.id, today);
            if derived != SiteStatus::Pending {
                v.status = derived;
            }
            v
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checkin::ledger::{DayEntry, Phase};

    fn day(
        site: &str,
        account: &str,
        date: &str,
        outcome: Option<CheckinOutcome>,
    ) -> (String, DayEntry) {
        let key = format!("{site}|{account}|daily|{date}");
        let entry = DayEntry {
            phase: Phase::Settled,
            instance: String::new(),
            trigger: "manual".into(),
            outcome,
            updated_at: 0,
            acknowledged: false,
            rechecks: 0,
            last_recheck_at: 0,
        };
        (key, entry)
    }

    fn ledger(rows: Vec<(String, DayEntry)>) -> Ledger {
        Ledger {
            version: 1,
            days: rows.into_iter().collect(),
            instances: Default::default(),
        }
    }

    fn ok() -> Option<CheckinOutcome> {
        Some(CheckinOutcome::CheckedIn {
            receipt: "签到成功".into(),
        })
    }

    fn hard() -> Option<CheckinOutcome> {
        Some(CheckinOutcome::SiteRejected {
            detail: "签到入口已下线".into(),
        })
    }

    fn soft() -> Option<CheckinOutcome> {
        Some(CheckinOutcome::Retryable {
            detail: "连接超时".into(),
        })
    }

    #[test]
    fn no_records_means_pending() {
        let l = ledger(vec![]);
        assert_eq!(status_of(&l, "site.a", "2026-12-12"), SiteStatus::Pending);
    }

    #[test]
    fn a_recent_success_marks_it_verified() {
        let l = ledger(vec![day("site.a", "u1", "2026-12-11", ok())]);
        assert_eq!(status_of(&l, "site.a", "2026-12-12"), SiteStatus::Verified);
    }

    #[test]
    fn an_old_success_marks_it_stale() {
        let l = ledger(vec![day("site.a", "u1", "2026-10-01", ok())]);
        assert_eq!(status_of(&l, "site.a", "2026-12-12"), SiteStatus::Stale);
    }

    #[test]
    fn three_hard_failures_without_any_success_mark_it_broken() {
        let l = ledger(vec![
            day("site.a", "u1", "2026-12-10", hard()),
            day("site.a", "u1", "2026-12-11", hard()),
            day("site.a", "u1", "2026-12-12", hard()),
        ]);
        assert_eq!(status_of(&l, "site.a", "2026-12-12"), SiteStatus::Broken);
    }

    /// 网络类失败说明不了站点坏没坏：一次断网不该把模板标成失效。
    #[test]
    fn network_failures_never_mark_a_site_broken() {
        let l = ledger(vec![
            day("site.a", "u1", "2026-12-10", soft()),
            day("site.a", "u1", "2026-12-11", soft()),
            day("site.a", "u1", "2026-12-12", soft()),
        ]);
        assert_eq!(status_of(&l, "site.a", "2026-12-12"), SiteStatus::Pending);
    }

    /// 两个账号同一天：一个成功一个失败，站点是好的。
    #[test]
    fn one_success_on_a_day_outweighs_a_failure() {
        let l = ledger(vec![
            day("site.a", "u1", "2026-12-12", hard()),
            day("site.a", "u2", "2026-12-12", ok()),
        ]);
        assert_eq!(status_of(&l, "site.a", "2026-12-12"), SiteStatus::Verified);
    }

    /// 账本里混着别的站点时不能串味。
    #[test]
    fn records_of_other_sites_are_ignored() {
        let l = ledger(vec![
            day("site.b", "u1", "2026-12-12", ok()),
            day("site.a", "u1", "2026-12-12", hard()),
        ]);
        assert_eq!(status_of(&l, "site.a", "2026-12-12"), SiteStatus::Pending);
    }

    /// 没有结论的登记（只提交、未落定）不参与判断。
    #[test]
    fn entries_without_an_outcome_are_skipped() {
        let l = ledger(vec![day("site.a", "u1", "2026-12-12", None)]);
        assert_eq!(status_of(&l, "site.a", "2026-12-12"), SiteStatus::Pending);
    }
}
