//! 本地刷步的目标决策：把任务时间、当日现值、步数设置翻译成「本次写多少」，
//! 以及最小间隔判定。与云端 `zepp::decide` 用同一套公式（`zepp::strategy`）。

use crate::config::StepSettings;
use crate::zepp::strategy::{self, Decision, DecisionInput};
use chrono::{DateTime, Local, NaiveDateTime, Timelike};

/// 计算本次目标。
///
/// `roll(lo, hi)` 返回闭区间随机值（测试可注入）。`cur` 只在回读校验开启时才有意义：
/// 不校验时不知道当日现值，`keep_higher` 与 `incremental` 都不生效。
pub fn decide(
    settings: &StepSettings,
    task_id: &str,
    now: DateTime<Local>,
    times: &[String],
    cur: Option<u32>,
    roll: &mut dyn FnMut(u32, u32) -> u32,
) -> Decision {
    let minutes = now.hour() * 60 + now.minute();
    let day = now.date_naive().to_string();
    let swing = if settings.daily_goal > 0 || settings.step_mode != strategy::StepMode::Range {
        1.0
    } else {
        strategy::swing_factor(settings.daily_swing_pct, task_id, &day)
    };
    let input = DecisionInput {
        settings,
        minutes,
        current: if settings.verify { cur } else { None },
        planned_remaining: strategy::remaining_slots(times, minutes),
        swing,
    };
    strategy::decide(&input, roll)
}

/// 距上次成功写入不足最小间隔时返回原因；`force` 时返回 None（手动二次确认越过）。
pub fn min_gap_block(
    settings: &StepSettings,
    last_success: Option<NaiveDateTime>,
    now: DateTime<Local>,
    force: bool,
) -> Option<String> {
    if force || settings.min_gap_mins == 0 {
        return None;
    }
    let last = last_success?;
    let gap = now.naive_local().signed_duration_since(last);
    let mins = gap.num_minutes().max(0);
    if mins < i64::from(settings.min_gap_mins) {
        return Some(format!(
            "距上次成功写入仅 {mins} 分钟（最小间隔 {} 分钟），本次跳过",
            settings.min_gap_mins
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zepp::strategy::StepMode;

    fn at(h: u32, m: u32) -> DateTime<Local> {
        use chrono::TimeZone;
        Local
            .with_ymd_and_hms(2026, 12, 18, h, m, 0)
            .single()
            .unwrap()
    }

    #[test]
    fn range_uses_the_time_of_day_without_reading_when_verify_is_off() {
        let s = StepSettings {
            verify: false,
            ..Default::default()
        };
        let d = decide(&s, "t", at(22, 0), &["08:30".into()], None, &mut |lo, _| lo);
        assert_eq!(d, Decision::Target(18_000));
        // 未回读时即使给了 current 也不追加
        let d = decide(
            &s,
            "t",
            at(22, 0),
            &["08:30".into()],
            Some(30_000),
            &mut |lo, _| lo,
        );
        assert_eq!(d, Decision::Target(18_000));
    }

    #[test]
    fn incremental_goal_counts_remaining_plan_points() {
        let s = StepSettings {
            step_mode: StepMode::Incremental,
            daily_goal: 20_000,
            ..Default::default()
        };
        let times = vec!["08:30".to_string(), "12:39".into(), "22:49".into()];
        // 12:39 时今天还剩 22:49 一次 + 本次 = 2
        let d = decide(&s, "t", at(12, 40), &times, Some(6_667), &mut |lo, _| lo);
        assert_eq!(d, Decision::Target(13_334));
        // 22:50 之后只剩本次
        let d = decide(&s, "t", at(22, 50), &times, Some(13_334), &mut |lo, _| lo);
        assert_eq!(d, Decision::Target(20_000));
    }

    #[test]
    fn swing_changes_range_bounds_but_not_fixed() {
        let s = StepSettings {
            daily_swing_pct: 15,
            ..Default::default()
        };
        let d = decide(&s, "t", at(22, 0), &[], None, &mut |lo, hi| {
            if lo == hi { lo } else { hi }
        });
        match d {
            Decision::Target(v) => {
                assert!(
                    (21_250..=28_750).contains(&v),
                    "swing±15% 后上界应落在范围: {v}"
                );
            }
            other => panic!("{other:?}"),
        }
        let fixed = StepSettings {
            step_mode: StepMode::Fixed,
            fixed_step: 12_000,
            daily_swing_pct: 15,
            ..Default::default()
        };
        let d = decide(&fixed, "t", at(22, 0), &[], None, &mut |lo, _| lo);
        assert_eq!(d, Decision::Target(12_000));
    }

    #[test]
    fn min_gap_blocks_until_interval_passes_and_force_overrides() {
        let s = StepSettings {
            min_gap_mins: 60,
            ..Default::default()
        };
        let last = at(9, 0).naive_local();
        let blocked = min_gap_block(&s, Some(last), at(9, 30), false);
        assert!(blocked.is_some_and(|m| m.contains("仅 30 分钟")));
        assert!(min_gap_block(&s, Some(last), at(10, 0), false).is_none());
        assert!(min_gap_block(&s, Some(last), at(9, 30), true).is_none());
        assert!(min_gap_block(&s, None, at(9, 30), false).is_none());
    }
}
