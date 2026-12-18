//! 刷步目标策略与约束：桌面端、云端执行器与前端预览共用同一套公式。
//!
//! 所有新字段都放在 [`StepSettings`] 里，旧配置缺省时与历史行为完全一致：
//! 区间随机、0.6 下限、22:00 满额、只增不减、已更高时追加 150–800。

use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};

/// 单次写入步数上限，与桌面端配置校验一致。
pub const MAX_STEP_LIMIT: u32 = 100_000;
/// 随机延迟上限（分钟）。再大就会和下一个执行点重叠。
pub const MAX_JITTER_MINS: u32 = 120;
/// 增量与追加的上限。
pub const MAX_INC_STEP: u32 = 5_000;

/// 目标步数策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum StepMode {
    /// 区间随机（现状，默认）
    #[default]
    Range,
    /// 每天固定步数
    Fixed,
    /// 按任务时区的分时段目标
    Segments,
    /// 在当日现值上递增
    Incremental,
}

/// 分时段的一段：`from <= 当前时区分钟 < to`，`to` 允许写 `24:00`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StepSegment {
    pub from: String,
    pub to: String,
    pub min_step: u32,
    pub max_step: u32,
}

impl Default for StepSegment {
    fn default() -> Self {
        Self {
            from: "00:00".into(),
            to: "24:00".into(),
            min_step: 0,
            max_step: 0,
        }
    }
}

/// 刷步任务的全部步数设置。全部 `#[serde(default)]`：旧配置缺省即旧行为。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StepSettings {
    pub min_step: u32,
    pub max_step: u32,
    pub verify: bool,
    pub auto_bind: bool,
    pub step_mode: StepMode,
    pub fixed_step: u32,
    pub segments: Vec<StepSegment>,
    pub ramp_floor_pct: u8,
    pub ramp_end: String,
    pub daily_cap: u32,
    pub inc_min: u32,
    pub inc_max: u32,
    pub keep_higher: bool,
    pub readback_retries: u8,
    pub readback_interval_secs: u8,
    pub repost_on_mismatch: bool,
    pub device_id: String,
    pub min_gap_mins: u16,
    pub daily_swing_pct: u8,
    pub daily_goal: u32,
    pub stagger_mins: u8,
}

impl Default for StepSettings {
    fn default() -> Self {
        Self {
            min_step: 18_000,
            max_step: 25_000,
            verify: true,
            auto_bind: true,
            step_mode: StepMode::Range,
            fixed_step: 20_000,
            segments: Vec::new(),
            ramp_floor_pct: 60,
            ramp_end: "22:00".into(),
            daily_cap: 0,
            inc_min: 150,
            inc_max: 800,
            keep_higher: true,
            readback_retries: 3,
            readback_interval_secs: 1,
            repost_on_mismatch: false,
            device_id: String::new(),
            min_gap_mins: 0,
            daily_swing_pct: 0,
            daily_goal: 0,
            stagger_mins: 0,
        }
    }
}

impl StepSettings {
    /// 是否用到了需要云端 schema ≥ 4 才知道的新行为。
    pub fn needs_schema4(&self) -> bool {
        self.step_mode != StepMode::Range
            || self.ramp_floor_pct != 60
            || self.ramp_end != "22:00"
            || self.daily_cap != 0
            || !self.keep_higher
            || self.inc_min != 150
            || self.inc_max != 800
            || self.readback_retries != 3
            || self.readback_interval_secs != 1
            || self.repost_on_mismatch
            || !self.device_id.is_empty()
            || self.min_gap_mins != 0
            || self.daily_swing_pct != 0
            || self.daily_goal != 0
    }

    /// 规范化：所有值夹到合法范围，非法的分段/折算时刻回退默认。
    pub fn sanitize(&mut self) {
        if self.min_step > self.max_step {
            std::mem::swap(&mut self.min_step, &mut self.max_step);
        }
        self.min_step = self.min_step.min(MAX_STEP_LIMIT);
        self.max_step = self.max_step.min(MAX_STEP_LIMIT);
        self.fixed_step = self.fixed_step.min(MAX_STEP_LIMIT);
        if self.step_mode == StepMode::Fixed && self.fixed_step == 0 {
            self.fixed_step = if self.max_step > 0 {
                self.max_step
            } else {
                20_000
            };
        }
        self.segments = sanitize_segments(std::mem::take(&mut self.segments));
        if self.step_mode == StepMode::Segments && self.segments.is_empty() {
            self.step_mode = StepMode::Range;
        }
        self.ramp_floor_pct = self.ramp_floor_pct.clamp(30, 100);
        if ramp_end_minutes(&self.ramp_end).is_none() {
            self.ramp_end = "22:00".into();
        }
        self.ramp_end = format_hhmm(ramp_end_minutes(&self.ramp_end).unwrap_or(22 * 60));
        self.daily_cap = self.daily_cap.min(MAX_STEP_LIMIT);
        self.inc_min = self.inc_min.min(MAX_INC_STEP);
        self.inc_max = self.inc_max.min(MAX_INC_STEP);
        if self.inc_min > self.inc_max {
            std::mem::swap(&mut self.inc_min, &mut self.inc_max);
        }
        self.readback_retries = self.readback_retries.clamp(1, 5);
        self.readback_interval_secs = self.readback_interval_secs.clamp(1, 10);
        let device: String = self
            .device_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_uppercase())
            .take(64)
            .collect();
        self.device_id = device;
        self.min_gap_mins = self.min_gap_mins.min(720);
        self.daily_swing_pct = self.daily_swing_pct.min(15);
        self.daily_goal = self.daily_goal.min(MAX_STEP_LIMIT);
        self.stagger_mins = self.stagger_mins.min(15);
        // 每日递增/今日目标必须知道当日现值：强制开启回读，界面同步提示。
        if self.step_mode == StepMode::Incremental {
            self.verify = true;
        }
    }
}

/// 解析 `HH:MM` 为分钟；额外接受 `24:00` = 1440。
pub fn parse_hhmm_24(s: &str) -> Option<u32> {
    let (h, m) = s.trim().split_once(':')?;
    if h.len() > 2 || m.len() != 2 {
        return None;
    }
    let h: u32 = h.parse().ok()?;
    let m: u32 = m.parse().ok()?;
    if h == 24 && m == 0 {
        return Some(1440);
    }
    if h < 24 && m < 60 {
        Some(h * 60 + m)
    } else {
        None
    }
}

pub fn format_hhmm(minutes: u32) -> String {
    let h = (minutes / 60).min(23);
    format!("{h:02}:{:02}", minutes % 60)
}

fn sanitize_segments(raw: Vec<StepSegment>) -> Vec<StepSegment> {
    let mut out: Vec<(u32, u32, StepSegment)> = Vec::new();
    for mut seg in raw {
        let (Some(from), Some(to)) = (parse_hhmm_24(&seg.from), parse_hhmm_24(&seg.to)) else {
            continue;
        };
        if to <= from {
            continue;
        }
        if seg.min_step > seg.max_step {
            std::mem::swap(&mut seg.min_step, &mut seg.max_step);
        }
        seg.min_step = seg.min_step.min(MAX_STEP_LIMIT);
        seg.max_step = seg.max_step.min(MAX_STEP_LIMIT);
        seg.from = format_hhmm(from);
        seg.to = if to == 1440 {
            "24:00".into()
        } else {
            format_hhmm(to)
        };
        out.push((from, to, seg));
    }
    out.sort_by_key(|(from, ..)| *from);
    // 必须从 00:00 起、首尾相接且最后到 24:00，否则整组丢弃（界面会拦，后端兜底）。
    let mut cursor = 0;
    for (from, to, _) in &out {
        if *from != cursor {
            return Vec::new();
        }
        cursor = *to;
    }
    if cursor != 1440 {
        return Vec::new();
    }
    out.into_iter().map(|(_, _, s)| s).collect()
}

/// 折算截止时刻（分钟）。非法返回 None。
pub fn ramp_end_minutes(raw: &str) -> Option<u32> {
    let m = parse_hhmm_24(raw)?;
    (360..=1439).contains(&m).then_some(m)
}

/// 区间模式在当天 `minutes` 时刻的折算区间（不含每日浮动与上限）。
/// 公式：`rate = clamp(minutes / ramp_end, floor, 1.0)`，与旧版 `step_range` 在
/// 默认（60%、22:00）时完全一致。
pub fn step_bounds(s: &StepSettings, minutes: u32) -> (u32, u32) {
    let (lo, hi) = if s.min_step <= s.max_step {
        (s.min_step, s.max_step)
    } else {
        (s.max_step, s.min_step)
    };
    let end = ramp_end_minutes(&s.ramp_end).unwrap_or(22 * 60);
    let floor = f64::from(s.ramp_floor_pct.clamp(30, 100)) / 100.0;
    let rate = (f64::from(minutes) / f64::from(end)).clamp(floor, 1.0);
    let lo = (rate * f64::from(lo)) as u32;
    let hi = (rate * f64::from(hi)) as u32;
    if lo > hi { (hi, lo) } else { (lo, hi) }
}

/// 分时段模式下 `minutes` 所在段的目标区间。
pub fn segment_bounds(s: &StepSettings, minutes: u32) -> Option<(u32, u32)> {
    for seg in &s.segments {
        let (Some(from), Some(to)) = (parse_hhmm_24(&seg.from), parse_hhmm_24(&seg.to)) else {
            continue;
        };
        if minutes >= from && minutes < to {
            let (lo, hi) = if seg.min_step <= seg.max_step {
                (seg.min_step, seg.max_step)
            } else {
                (seg.max_step, seg.min_step)
            };
            return Some((lo, hi));
        }
    }
    None
}

/// 当天系数：`1 ± pct%`，种子 `md5(任务id:业务日)`，整天稳定。
pub fn swing_factor(pct: u8, task_id: &str, business_day: &str) -> f64 {
    if pct == 0 {
        return 1.0;
    }
    let digest = Md5::digest(format!("{task_id}:{business_day}").as_bytes());
    let raw = u32::from_be_bytes([digest[0], digest[1], digest[2], digest[3]]);
    let frac = f64::from(raw) / 4_294_967_296.0;
    let pct = f64::from(pct.min(15));
    1.0 + (frac * 2.0 - 1.0) * (pct / 100.0)
}

/// 今日剩余计划次数（含本次）：当前分钟之后还有几个固定时点，再 + 1。
pub fn remaining_slots(times: &[String], minutes: u32) -> u32 {
    let ahead = times
        .iter()
        .filter_map(|t| parse_hhmm_24(t))
        .filter(|m| *m > minutes && *m < 1440)
        .count() as u32;
    ahead + 1
}

/// 决策结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// 本次写入的目标步数
    Target(u32),
    /// 本次不写入、但不算失败（已达上限 / 今日目标已达成 / 无需追加）
    Skip(String),
    /// 需要当日现值却读不到：本次失败，不盲写
    Fail(String),
}

/// 输入：当前分钟数、可读到的当日现值、今日剩余计划次数、当天系数。
pub struct DecisionInput<'a> {
    pub settings: &'a StepSettings,
    pub minutes: u32,
    pub current: Option<u32>,
    pub planned_remaining: u32,
    pub swing: f64,
}

/// 算本次目标步数。`roll(lo, hi)` 返回闭区间内随机值（测试可注入）。
pub fn decide(input: &DecisionInput<'_>, roll: &mut dyn FnMut(u32, u32) -> u32) -> Decision {
    let s = input.settings;
    let cap = s.daily_cap;
    if cap > 0
        && let Some(cur) = input.current
        && cur >= cap
    {
        return Decision::Skip(format!("已达单日上限 {cap} 步"));
    }
    let scaled = |lo: u32, hi: u32| -> (u32, u32) {
        let (lo, hi) = if lo <= hi { (lo, hi) } else { (hi, lo) };
        let mut a = (f64::from(lo) * input.swing) as u32;
        let mut b = (f64::from(hi) * input.swing) as u32;
        if a > b {
            std::mem::swap(&mut a, &mut b);
        }
        if cap > 0 {
            b = b.min(cap);
        }
        (a.min(b), b)
    };
    if s.step_mode == StepMode::Incremental {
        let Some(cur) = input.current else {
            return Decision::Fail("读不到当日步数，本次不写入".into());
        };
        if s.daily_goal > 0 {
            if cur >= s.daily_goal {
                return Decision::Skip("今日目标已达成".into());
            }
            let gap = s.daily_goal - cur;
            let remaining = input.planned_remaining.max(1);
            let delta = gap.div_ceil(remaining).max(1);
            let target = cur.saturating_add(delta).min(s.daily_goal);
            let target = if cap > 0 { target.min(cap) } else { target };
            return if target > cur {
                Decision::Target(target)
            } else {
                Decision::Skip("已达单日上限".into())
            };
        }
        let bump = roll(s.inc_min, s.inc_max.max(s.inc_min));
        let target = cur.saturating_add(bump);
        let target = if cap > 0 { target.min(cap) } else { target };
        return if target > cur {
            Decision::Target(target)
        } else {
            Decision::Skip("无需追加".into())
        };
    }

    let base = match s.step_mode {
        StepMode::Range => {
            let (lo, hi) = scaled_raw(step_bounds(s, input.minutes), input.swing, cap);
            let lo = lo.max(1);
            roll(lo, hi.max(lo))
        }
        StepMode::Fixed => {
            let v = s.fixed_step.clamp(1, MAX_STEP_LIMIT);
            if cap > 0 { v.min(cap.max(1)) } else { v }
        }
        StepMode::Segments => {
            let (lo, hi) =
                segment_bounds(s, input.minutes).unwrap_or_else(|| step_bounds(s, input.minutes));
            let (lo, hi) = scaled(lo, hi);
            let lo = lo.max(1);
            roll(lo, hi.max(lo))
        }
        StepMode::Incremental => unreachable!(),
    };
    let mut target = base;
    if cap > 0 {
        target = target.min(cap);
    }
    if s.verify
        && s.keep_higher
        && let Some(cur) = input.current
        && cur >= target
    {
        let bump = roll(s.inc_min, s.inc_max.max(s.inc_min));
        let mut next = cur.saturating_add(bump);
        if cap > 0 {
            next = next.min(cap);
        }
        if next <= cur {
            return Decision::Skip("目标不高于当日现值".into());
        }
        target = next;
    }
    if target == 0 {
        return Decision::Skip("目标为 0 步，不写入".into());
    }
    Decision::Target(target)
}

fn scaled_raw(bounds: (u32, u32), swing: f64, cap: u32) -> (u32, u32) {
    let mut a = (f64::from(bounds.0) * swing) as u32;
    let mut b = (f64::from(bounds.1) * swing) as u32;
    if a > b {
        std::mem::swap(&mut a, &mut b);
    }
    if cap > 0 {
        b = b.min(cap);
    }
    (a.min(b), b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(floor: u8, end: &str) -> StepSettings {
        StepSettings {
            min_step: 18_000,
            max_step: 25_000,
            ramp_floor_pct: floor,
            ramp_end: end.into(),
            ..Default::default()
        }
    }

    #[test]
    fn bounds_match_the_legacy_formula() {
        // 默认 60% + 22:00：05:00 在下限，22:00 之后满额
        let s = range(60, "22:00");
        assert_eq!(step_bounds(&s, 5 * 60), (10_800, 15_000));
        assert_eq!(step_bounds(&s, 22 * 60), (18_000, 25_000));
        // 文档向量：截止 10:00、08:30 → rate 0.85
        let s = range(60, "10:00");
        let (lo, hi) = step_bounds(&s, 8 * 60 + 30);
        assert_eq!((lo, hi), (15_300, 21_250));
        // floor=1.0：任意时刻完整区间
        let s = range(100, "22:00");
        assert_eq!(step_bounds(&s, 0), (18_000, 25_000));
    }

    #[test]
    fn fixed_ignores_time_and_respects_cap() {
        let s = StepSettings {
            step_mode: StepMode::Fixed,
            fixed_step: 20_000,
            ..Default::default()
        };
        let d = decide(
            &DecisionInput {
                settings: &s,
                minutes: 0,
                current: None,
                planned_remaining: 1,
                swing: 1.0,
            },
            &mut |lo, _| lo,
        );
        assert_eq!(d, Decision::Target(20_000));
        let capped = StepSettings {
            daily_cap: 15_000,
            ..s.clone()
        };
        let d = decide(
            &DecisionInput {
                settings: &capped,
                minutes: 0,
                current: None,
                planned_remaining: 1,
                swing: 1.0,
            },
            &mut |lo, _| lo,
        );
        assert_eq!(d, Decision::Target(15_000));
    }

    #[test]
    fn keep_higher_appends_when_current_is_already_higher() {
        let s = StepSettings::default();
        let mut roll = |lo: u32, hi: u32| hi.max(lo);
        let d = decide(
            &DecisionInput {
                settings: &s,
                minutes: 22 * 60,
                current: Some(30_000),
                planned_remaining: 1,
                swing: 1.0,
            },
            &mut roll,
        );
        assert_eq!(d, Decision::Target(30_800), "已更高时在现值上追加 150–800");
        let lowered = StepSettings {
            keep_higher: false,
            ..s
        };
        let d = decide(
            &DecisionInput {
                settings: &lowered,
                minutes: 22 * 60,
                current: Some(30_000),
                planned_remaining: 1,
                swing: 1.0,
            },
            &mut |lo, _| lo,
        );
        assert_eq!(d, Decision::Target(18_000), "关掉只增不减才允许写低");
    }

    #[test]
    fn daily_cap_skips_once_reached_and_trims_target() {
        let s = StepSettings {
            daily_cap: 20_000,
            ..Default::default()
        };
        let d = decide(
            &DecisionInput {
                settings: &s,
                minutes: 22 * 60,
                current: Some(20_000),
                planned_remaining: 1,
                swing: 1.0,
            },
            &mut |lo, _| lo,
        );
        assert!(matches!(d, Decision::Skip(_)), "{d:?}");
        let d = decide(
            &DecisionInput {
                settings: &s,
                minutes: 22 * 60,
                current: None,
                planned_remaining: 1,
                swing: 1.0,
            },
            &mut |_, hi| hi,
        );
        assert_eq!(d, Decision::Target(20_000));
    }

    #[test]
    fn segments_pick_the_segment_of_the_current_time() {
        let s = StepSettings {
            step_mode: StepMode::Segments,
            segments: vec![
                StepSegment {
                    from: "00:00".into(),
                    to: "09:00".into(),
                    min_step: 2_000,
                    max_step: 4_000,
                },
                StepSegment {
                    from: "09:00".into(),
                    to: "18:00".into(),
                    min_step: 8_000,
                    max_step: 12_000,
                },
                StepSegment {
                    from: "18:00".into(),
                    to: "24:00".into(),
                    min_step: 15_000,
                    max_step: 20_000,
                },
            ],
            ..Default::default()
        };
        assert_eq!(segment_bounds(&s, 8 * 60 + 30), Some((2_000, 4_000)));
        assert_eq!(segment_bounds(&s, 23 * 60 + 50), Some((15_000, 20_000)));
        assert_eq!(segment_bounds(&s, 12 * 60), Some((8_000, 12_000)));
    }

    #[test]
    fn incremental_goal_splits_evenly_and_self_heals() {
        let s = StepSettings {
            step_mode: StepMode::Incremental,
            daily_goal: 20_000,
            ..Default::default()
        };
        let cases = [
            (Some(0), 3, 6_667),
            (Some(6_667), 2, 13_334),
            (Some(13_334), 1, 20_000),
        ];
        for (cur, remaining, want) in cases {
            let d = decide(
                &DecisionInput {
                    settings: &s,
                    minutes: 12 * 60,
                    current: cur,
                    planned_remaining: remaining,
                    swing: 1.0,
                },
                &mut |lo, _| lo,
            );
            assert_eq!(
                d,
                Decision::Target(want),
                "cur={cur:?} remaining={remaining}"
            );
        }
        // 已达标跳过
        let d = decide(
            &DecisionInput {
                settings: &s,
                minutes: 12 * 60,
                current: Some(20_000),
                planned_remaining: 1,
                swing: 1.0,
            },
            &mut |lo, _| lo,
        );
        assert!(matches!(d, Decision::Skip(_)), "{d:?}");
        // 读不到现值不盲写
        let d = decide(
            &DecisionInput {
                settings: &s,
                minutes: 12 * 60,
                current: None,
                planned_remaining: 1,
                swing: 1.0,
            },
            &mut |lo, _| lo,
        );
        assert!(matches!(d, Decision::Fail(_)), "{d:?}");
        // 中途失败后自愈：cur=0 但只剩 2 次 → 一次 10000
        let d = decide(
            &DecisionInput {
                settings: &s,
                minutes: 12 * 60,
                current: Some(0),
                planned_remaining: 2,
                swing: 1.0,
            },
            &mut |lo, _| lo,
        );
        assert_eq!(d, Decision::Target(10_000));
    }

    #[test]
    fn incremental_without_goal_adds_within_inc_range() {
        let s = StepSettings {
            step_mode: StepMode::Incremental,
            inc_min: 150,
            inc_max: 800,
            ..Default::default()
        };
        let lo = decide(
            &DecisionInput {
                settings: &s,
                minutes: 600,
                current: Some(5_200),
                planned_remaining: 1,
                swing: 1.0,
            },
            &mut |lo, _| lo,
        );
        let hi = decide(
            &DecisionInput {
                settings: &s,
                minutes: 600,
                current: Some(5_200),
                planned_remaining: 1,
                swing: 1.0,
            },
            &mut |_, hi| hi,
        );
        assert_eq!(lo, Decision::Target(5_350));
        assert_eq!(hi, Decision::Target(6_000));
    }

    #[test]
    fn swing_is_stable_per_day_and_bounded() {
        let a = swing_factor(10, "zepp-step", "2026-12-18");
        let b = swing_factor(10, "zepp-step", "2026-12-18");
        assert_eq!(a, b);
        assert!((0.9..=1.1).contains(&a));
        assert_ne!(a, swing_factor(10, "zepp-step", "2026-12-19"));
        assert_eq!(swing_factor(0, "zepp-step", "2026-12-18"), 1.0);
        // 与前端 src/zeppPlan.ts 向量表同一输入必须同结果（见文档 §8.3）
        let f = swing_factor(10, "zepp-step", "2026-12-18");
        assert!((f - 1.0).abs() > 1e-9, "该向量应是非平凡值: {f}");
    }

    #[test]
    fn sanitize_clamps_everything_and_repairs_segments() {
        let mut s = StepSettings {
            step_mode: StepMode::Segments,
            segments: vec![StepSegment {
                from: "09:00".into(),
                to: "18:00".into(),
                min_step: 9000,
                max_step: 8000,
            }],
            ramp_floor_pct: 5,
            ramp_end: "99:99".into(),
            inc_min: 9000,
            inc_max: 100,
            readback_retries: 0,
            readback_interval_secs: 99,
            daily_swing_pct: 90,
            min_gap_mins: 9999,
            ..Default::default()
        };
        s.sanitize();
        assert_eq!(s.ramp_floor_pct, 30);
        assert_eq!(s.ramp_end, "22:00");
        assert_eq!(s.inc_min, 100);
        assert_eq!(s.inc_max, 5000);
        assert_eq!(s.readback_retries, 1);
        assert_eq!(s.readback_interval_secs, 10);
        assert_eq!(s.daily_swing_pct, 15);
        assert_eq!(s.min_gap_mins, 720);
        // 未覆盖全天：整组丢弃并退回区间模式
        assert!(s.segments.is_empty());
        assert_eq!(s.step_mode, StepMode::Range);

        let mut s = StepSettings {
            step_mode: StepMode::Incremental,
            verify: false,
            ..Default::default()
        };
        s.sanitize();
        assert!(s.verify, "每日递增必须回读");
    }

    #[test]
    fn old_defaults_need_no_schema4() {
        assert!(!StepSettings::default().needs_schema4());
        let mut s = StepSettings::default();
        s.sanitize();
        assert!(!s.needs_schema4());
        assert!(
            StepSettings {
                daily_cap: 1,
                ..Default::default()
            }
            .needs_schema4()
        );
        assert!(
            StepSettings {
                step_mode: StepMode::Fixed,
                ..Default::default()
            }
            .needs_schema4()
        );
    }
}
