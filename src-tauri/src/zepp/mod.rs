pub mod aes;
pub mod auth;
pub mod device;
#[path = "../../../cloud/src/zepp_策略.rs"]
pub mod strategy;
pub mod submit;

use anyhow::Result;
use chrono::{Local, Timelike};
use rand::Rng;

pub use auth::Tokens;
pub use device::Device;
pub use strategy::{Decision, DecisionInput, StepMode, StepSegment, StepSettings};

/// 按当前时刻计算步数随机区间（仅区间模式的旧口径，等价于默认 StepSettings）。
/// `rate = clamp(分钟数 / ramp_end, ramp_floor, 1.0)`，默认 0.6 下限、22:00 满额。
/// 入参顺序不做假设：min > max 时自动交换，保证返回值恒满足 lo <= hi
/// （否则调用方 `hi - lo` 会 u32 下溢，debug 下直接 panic）。
pub fn step_range(min_step: u32, max_step: u32) -> (u32, u32) {
    let s = StepSettings {
        min_step,
        max_step,
        ramp_floor_pct: 60,
        ramp_end: "22:00".into(),
        ..Default::default()
    };
    let now = Local::now();
    let minutes = now.hour() * 60 + now.minute();
    strategy::step_bounds(&s, minutes)
}

pub struct StepResult {
    pub user: String,
    pub step: u32,
    pub device: Device,
    pub cloud_step: Option<u64>,
}

/// 完整跑一次：登录 -> 查设备 -> 提交 -> 回读校验。
pub fn run_once(user: &str, password: &str, min_step: u32, max_step: u32) -> Result<StepResult> {
    // 测试模式：已有 token 缓存时可直接注入，Phase 1 先走完整登录
    let tokens = auth::login(user, password)?;
    let device = device::ensure_bound_device(&tokens.app_token, &tokens.user_id, true)?
        .ok_or_else(|| anyhow::anyhow!("账号没有绑定任何设备"))?
        .device;
    let (lo, hi) = step_range(min_step, max_step);
    let step = rand::thread_rng().gen_range(lo..=hi);
    submit::post_step(step, &tokens.app_token, &tokens.user_id, &device.device_id)?;
    // 回读失败不算致命错误，只是报告 None
    let cloud = submit::read_today_steps(&tokens.app_token, &tokens.user_id).unwrap_or(None);
    Ok(StepResult {
        user: user.to_string(),
        step,
        device,
        cloud_step: cloud,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_range_never_returns_inverted_bounds() {
        // 历史上 min > max 时返回 lo > hi，调用方 hi - lo 直接 u32 下溢 panic
        let (lo, hi) = step_range(30_000, 25_000);
        assert!(lo <= hi, "反向入参必须被纠正，否则调用方会下溢");
        assert_eq!(
            (lo, hi),
            step_range(25_000, 30_000),
            "交换入参应得到同一区间"
        );

        let (lo2, hi2) = step_range(18_000, 25_000);
        assert!(lo2 <= hi2);
        // 0.6 下限：任何时刻下界都不低于 0.6 * min_step
        assert!(lo2 >= 10_800, "下限失效会让早上写入不到 1w 步");
    }
}
