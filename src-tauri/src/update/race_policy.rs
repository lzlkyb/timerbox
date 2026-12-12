//! 竞速策略：纯函数，不依赖 Tauri 与网络，所以能被单测钉死。
//!
//! ## 为什么要「探速再决定」而不是「并发下同一份包」
//!
//! 并发下同一份包听起来更快，实际是错的：三个源各下 3MB，总流量 9MB，用户等的是
//! 「最慢那个完成」还是「最先把 3MB 下完」？如果是后者，那等于必须有一个源先下完，
//! 而它已经在下了 —— 多余的流量全部浪费。所以正确做法是：**主连接照下，另开一条只
//! 采样、随时可弃的候选连接**，只有当候选明显更快时才让它接管。
//!
//! ## 与 cc-bridge 的差异（本项目的包更小，预算必须跟着缩）
//!
//! cc-bridge 的安装包是几十 MB，所以写死 `probe_bytes = 2MB`、`total_bytes = 4MB` 很合理
//! —— 探 2MB 只占整包的几个百分点。
//!
//! 但 TimerBox 的包只有约 **3.2MB**。同样的 2MB 预算意味着：探测阶段就要把一个源
//! 下掉三分之二，`total_bytes = 4MB` 更是超过了整包 —— 等于「探着探着包都下完了」。
//! 这不但没省时间，反而让最慢的那个源也吃满预算。
//!
//! 所以这里改成**按包大小自适应**：
//!
//! - 总预算 `total_bytes = 包大小 × 35%`，封顶 4MB。3.2MB 的包只花 ~1.1MB 探速。
//! - 单次采样 `probe_bytes = 包大小 × 12%`，封顶 1MB，下限 64KB。够算出速度，又不至于
//!   把包下掉大半。
//! - 包小于 1MB 直接跳过竞争：这么小的包，主连接下完的时间比探速决策还短。

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// 竞速预算。所有上限都从包大小推出来，不写死绝对字节数。
#[derive(Clone, Copy, Debug)]
pub struct Policy {
    /// 测速窗口：在这段时间内平均，避免被单个 chunk 的抖动带偏
    pub window: Duration,
    /// 低于这个速率认为「主连接太慢，值得一试其他源」
    pub slow_rate: f64,
    /// 候选至少采样这么久才有资格被比较（TTFB 不计入）
    pub sample: Duration,
    /// 单次候选探测的最长时间
    pub probe_time: Duration,
    /// 单次候选探测最多吃掉的字节
    pub probe_bytes: u64,
    /// 所有候选加起来的总时间预算
    pub total_time: Duration,
    /// 所有候选加起来的总字节预算
    pub total_bytes: u64,
    /// 接管要求「至少省这么多秒」：纯粹按比例会在快完成时来回抖
    pub min_saving: f64,
}

/// 低于这个包大小就不值得竞速。
pub const MIN_RACE_BYTES: u64 = 1024 * 1024;

impl Policy {
    /// 按包大小推导全部预算。
    ///
    /// ## 关键：不只是字节预算要缩，**时间预算也必须缩**
    ///
    /// 我一开始只缩了 `probe_bytes` / `total_bytes`，把 `window` 留在 6 秒 ——
    /// 结果集成测试立刻抓到问题：900KB 的包在 200KB/s 的源上 4.5 秒就下完了，
    /// **6 秒的测速窗口永远填不满**，于是 `primary_rate` 恒为 0，
    /// 「主连接太慢」这个条件永远不成立，切源能力形同虚设。
    ///
    /// 换算方式：先估「在可接受速度下这个包要下多久」，再按比例分配各段预算。
    /// 这样大包的绝对预算仍然充裕，小包的决策也不会慢于下载本身。
    pub fn for_package(total: Option<u64>) -> Self {
        let size = total.unwrap_or(MIN_RACE_BYTES);
        let base = Self::default();
        if size < MIN_RACE_BYTES {
            // 小包：字节预算压到 0，调用方据此跳过候选探测。
            // 但**时间预算仍要按包缩放**：这个函数的结果可能被用来判断「主连接是不是
            // 太慢」，而 6 秒窗口对 900KB 的包来说比整个下载还长 —— 留默认值会让
            // 「慢」这个判定永远不成立（集成测试抓过这个）。
            let span = size as f64 / base.slow_rate;
            return Self {
                window: Duration::from_secs_f64((span * 0.30).clamp(0.5, 3.0)),
                sample: Duration::from_secs_f64((span * 0.12).clamp(0.2, 1.0)),
                probe_time: Duration::from_secs_f64((span * 0.50).clamp(1.0, 6.0)),
                total_time: Duration::from_secs_f64((span * 0.80).clamp(1.5, 12.0)),
                min_saving: (span * 0.30).clamp(0.5, 3.0),
                probe_bytes: 0,
                total_bytes: 0,
                ..base
            };
        }
        // 在「刚好可接受」的速度下，这个包要下多久
        let span = size as f64 / base.slow_rate;
        let secs = |ratio: f64, min: f64, max: f64| {
            Duration::from_secs_f64((span * ratio).clamp(min, max))
        };
        Self {
            // 测速窗口占整个下载时长的 30%，否则「变慢」还没来得及被判定就下完了
            window: secs(0.30, 0.8, 3.0),
            // 候选至少要观察到「一个像样的时间片」才允许比较
            sample: secs(0.12, 0.3, 1.0),
            probe_time: secs(0.50, 2.0, 6.0),
            probe_bytes: (size * 12 / 100).clamp(64 * 1024, 1024 * 1024),
            total_time: secs(0.80, 3.0, 12.0),
            total_bytes: (size * 35 / 100).min(4 * 1024 * 1024),
            // 要求省下的绝对时间：不能超过整个下载时长的 30%，否则小包永远切不动
            min_saving: (span * 0.30).clamp(0.8, 3.0),
            ..base
        }
    }

    /// 这个包值不值得开候选连接。
    pub fn worth_racing(&self) -> bool {
        self.total_bytes > 0 && self.probe_bytes > 0
    }

    /// 多久没有新字节算「停住」。取测速窗口的长度：一整个窗口颗粒无收，
    /// 比任何「慢」都慢；而正常抖动远不到这个量级。
    pub fn stall_after(&self) -> Duration {
        self.window
    }
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            window: Duration::from_secs(6),
            // 2.5MB / 6s ≈ 417KB/s：TimerBox 的包在慢源上就是这个量级
            slow_rate: 2_500_000.0 / 6.0,
            sample: Duration::from_secs(1),
            probe_time: Duration::from_secs(6),
            probe_bytes: 384 * 1024,
            total_time: Duration::from_secs(12),
            total_bytes: 1024 * 1024,
            min_saving: 3.0,
        }
    }
}

/// 滑动窗口测速：只统计窗口内的增量，不会把「开盘时下的 5MB」算进当前速度。
///
/// 这一点很关键：主连接前期下的字节多，用累计平均会让「后来变慢」永远显示成正常速度，
/// 于是永远不换源。
#[derive(Default)]
pub struct Meter(VecDeque<(Instant, u64)>);

impl Meter {
    /// 记录一次采样，返回窗口内的平均速度（字节/秒）。窗口没填满时返回 None。
    pub fn observe(&mut self, now: Instant, received: u64, window: Duration) -> Option<f64> {
        self.0.push_back((now, received));
        // 保留至少两个点，且左端点必须在窗口之外才好裁剪
        while self.0.len() > 2 && now.saturating_duration_since(self.0[1].0) >= window {
            self.0.pop_front();
        }
        let (start, base) = *self.0.front()?;
        let elapsed = now.saturating_duration_since(start);
        (elapsed >= window && !elapsed.is_zero())
            .then(|| received.saturating_sub(base) as f64 / elapsed.as_secs_f64())
    }
}

/// 该不该让候选接管主连接？
///
/// 比较的是**剩余耗时**而不是当前速度：候选有自己已下的进度（`c`），如果它已经下到
/// 尾巴上了，即便速度只快一点也可能真的更早完成。反过来，主连接快完成时不该切 ——
/// 切一次要丢弃并重建落盘上下文。
///
/// 三条门槛同时满足才切：
/// 1. 两边都知道总长度，且**是同一个总长度**（不同长度的包根本不是一个文件）；
/// 2. 候选的剩余时间 ≤ 主连接的 70%；
/// 3. 至少省下 `min_saving` 秒（避免在快完成时因零点几秒的差距来回抖）。
///
/// 主连接已经**停住**（调用方把速率记为 0）时后两条不适用：它的剩余耗时是无穷大，
/// 任何还在动的候选都更早完成。只认「慢但在动」会漏掉最糟的情况。
pub fn worth_switching(
    primary: (usize, Option<u64>, f64),
    candidate: (usize, Option<u64>, f64),
    min_saving: f64,
) -> bool {
    let ((p, Some(pt), pr), (c, Some(ct), cr)) = (primary, candidate) else {
        return false;
    };
    if pt != ct || cr <= 0.0 || !pr.is_finite() || !cr.is_finite() {
        return false;
    }
    if pr <= 0.0 {
        return true;
    }
    let old = pt.saturating_sub(p as u64) as f64 / pr;
    let new = ct.saturating_sub(c as u64) as f64 / cr;
    new <= old * 0.7 && old - new >= min_saving
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_budget_scales_with_package_size() {
        // 这是本项目相对 cc-bridge 的主要调整：3.2MB 的包不能按几十 MB 的包配预算
        let small = Policy::for_package(Some(3_200_000));
        assert!(
            small.probe_bytes <= 400_000,
            "3.2MB 的包不该一次探掉 2MB，实际 {}",
            small.probe_bytes
        );
        assert!(
            small.total_bytes <= 1_200_000,
            "总预算不该超过整包的三分之一，实际 {}",
            small.total_bytes
        );
        // 大包才允许吃到上限
        let large = Policy::for_package(Some(80 * 1024 * 1024));
        assert_eq!(large.probe_bytes, 1024 * 1024);
        assert_eq!(large.total_bytes, 4 * 1024 * 1024);
    }

    /// 时间预算也必须随包缩小。这条是集成测试抓出来的：
    /// 900KB 的包在 200KB/s 源上 4.5 秒下完，6 秒的 `window` 永远填不满，
    /// 于是 `primary_rate` 恒为 0，"太慢"永不成立，切源形同虚设。
    #[test]
    fn time_budget_shrinks_with_package_too() {
        let small = Policy::for_package(Some(900 * 1024));
        assert!(
            small.window < Duration::from_secs(3),
            "1MB 级的包不该用 6 秒测速窗口，实际 {:?}",
            small.window
        );
        assert!(
            small.min_saving <= 1.5,
            "小包要求省 3 秒等于永不切换，实际 {}",
            small.min_saving
        );
        // 大包的时间预算仍然充裕（不能因为小包调紧就把大包也弄得太急）
        let large = Policy::for_package(Some(80 * 1024 * 1024));
        assert!(large.window >= Duration::from_secs(2));
        assert!(large.min_saving >= 2.0);
    }

    /// 预算必须自洽：给候选的时间不能短于「采样 + 判定」所需。
    #[test]
    fn budget_is_internally_consistent() {
        for size in [1_048_576u64, 3_200_000, 12_000_000, 80 * 1024 * 1024] {
            let p = Policy::for_package(Some(size));
            assert!(
                p.sample <= p.probe_time,
                "size={size}: sample 不能超过 probe_time"
            );
            assert!(
                p.probe_time <= p.total_time,
                "size={size}: 单次探测不能超过总预算"
            );
            assert!(
                p.window <= p.total_time,
                "size={size}: 测速窗口不能超过总预算"
            );
            assert!(
                p.probe_bytes <= p.total_bytes,
                "size={size}: 单次探测字节不能超总字节"
            );
        }
    }

    #[test]
    fn tiny_package_skips_racing_entirely() {
        // 小于 1MB：下完比决策还快，任何探测都是纯浪费
        let policy = Policy::for_package(Some(200 * 1024));
        assert!(!policy.worth_racing());
        assert_eq!(policy.total_bytes, 0);
    }

    #[test]
    fn unknown_size_still_races_with_small_budget() {
        // 总长未知（源没给 Content-Length）时不能因此放弃换源能力
        let policy = Policy::for_package(None);
        assert!(policy.worth_racing());
        assert!(policy.total_bytes <= 1024 * 1024);
    }

    #[test]
    fn switch_requires_a_real_eta_win() {
        // 主连接 12MB 还剩 2MB，200KB/s → 剩 10s；候选 500KB/s，已下 0.5MB → 剩 23s。不该切。
        assert!(!worth_switching(
            (10_000_000, Some(12_000_000), 200_000.0),
            (500_000, Some(12_000_000), 500_000.0),
            3.0
        ));
        // 主连接已下 2MB / 12MB，200KB/s → 剩 50s；候选 1MB/s 且已下 2.5MB → 剩 9.5s。该切。
        assert!(worth_switching(
            (2_000_000, Some(12_000_000), 200_000.0),
            (2_500_000, Some(12_000_000), 1_000_000.0),
            3.0
        ));
    }

    #[test]
    fn near_completion_does_not_switch() {
        // 主连接只剩 0.2MB 就完了，为了「更快」重建落盘上下文纯属自找麻烦
        assert!(!worth_switching(
            (11_800_000, Some(12_000_000), 200_000.0),
            (11_900_000, Some(12_000_000), 1_000_000.0),
            3.0
        ));
    }

    #[test]
    fn ambiguous_inputs_never_switch() {
        let primary = (0, Some(12_000_000), 200_000.0);
        for candidate in [
            (0, None, 2_000_000.0),             // 总长未知
            (0, Some(13_000_000), 2_000_000.0), // 总长不同 = 不是同一个文件
            (0, Some(12_000_000), f64::NAN),    // NaN 速度
            (0, Some(12_000_000), 250_000.0),   // 只快一点点
            (0, Some(12_000_000), 0.0),         // 零速
        ] {
            assert!(!worth_switching(primary, candidate, 3.0), "{candidate:?}");
        }
    }

    /// 主连接完全停住时必须能被接管。调用方只在「一个测速窗口内没有新字节」时
    /// 才把速率记成 0，所以这里的 0 就是「停住」，不是「还没开始测」。
    #[test]
    fn stopped_primary_loses_to_any_moving_candidate() {
        // 主连接停在 1MB 处；候选只比它多一点点，速度也一般 —— 仍然该切
        assert!(worth_switching(
            (1_000_000, Some(12_000_000), 0.0),
            (1_100_000, Some(12_000_000), 150_000.0),
            3.0
        ));
        // 但候选自己也没动、或总长对不上、或速度不是数，就不切
        assert!(!worth_switching(
            (1_000_000, Some(12_000_000), 0.0),
            (1_100_000, Some(12_000_000), 0.0),
            3.0
        ));
        assert!(!worth_switching(
            (1_000_000, Some(12_000_000), 0.0),
            (1_100_000, Some(13_000_000), 150_000.0),
            3.0
        ));
        assert!(!worth_switching(
            (1_000_000, Some(12_000_000), f64::NAN),
            (1_100_000, Some(12_000_000), 150_000.0),
            3.0
        ));
    }

    /// 「停住」的门槛就是测速窗口：包越小窗口越短，判定跟着下载时长缩放。
    #[test]
    fn stall_threshold_follows_the_metering_window() {
        for size in [3_200_000u64, 80 * 1024 * 1024] {
            let policy = Policy::for_package(Some(size));
            assert_eq!(policy.stall_after(), policy.window, "size={size}");
        }
    }

    #[test]
    fn meter_detects_a_later_slowdown() {
        // 累计平均会让「后段变慢」看起来一直正常，所以必须是滑动窗口
        let start = Instant::now();
        let mut meter = Meter::default();
        assert_eq!(
            meter.observe(start, 5_000_000, Duration::from_secs(6)),
            None
        );
        // 前 6 秒下了 6MB → 1MB/s
        assert_eq!(
            meter.observe(
                start + Duration::from_secs(6),
                11_000_000,
                Duration::from_secs(6)
            ),
            Some(1_000_000.0)
        );
        // 之后 6 秒只下了 60KB → 10KB/s。若不看窗口会算出 ~0.9MB/s，永远不换源。
        assert_eq!(
            meter.observe(
                start + Duration::from_secs(12),
                11_060_000,
                Duration::from_secs(6)
            ),
            Some(10_000.0)
        );
    }
}
