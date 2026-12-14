//! Phase 1 命令行原型：验证登录 -> 查设备 -> 提交 -> 回读校验全链路。
//!
//! 用法（在 src-tauri 目录下）：
//!   cargo run --example phase1 -- --user 账号 --pwd 密码 [--min 18000] [--max 25000]
//!
//! 放在 examples/ 而不是 src/bin/：tauri 的 bundler 会把每个 [[bin]] 都当作
//! 要打进安装包的文件，universal 构建只 lipo 主二进制，phase1 不存在于合并
//! 目录，mac 打包会失败。examples 不参与打包。

use timerbox_lib::zepp;

fn arg(args: &[String], key: &str) -> Option<String> {
    args.iter()
        .position(|a| a == key)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let user = arg(&args, "--user").ok_or_else(|| anyhow::anyhow!("缺少 --user"))?;
    let password = arg(&args, "--pwd").ok_or_else(|| anyhow::anyhow!("缺少 --pwd"))?;
    let min_step: u32 = arg(&args, "--min")
        .and_then(|s| s.parse().ok())
        .unwrap_or(18000);
    let max_step: u32 = arg(&args, "--max")
        .and_then(|s| s.parse().ok())
        .unwrap_or(25000);

    println!("=== TimerBox Phase 1 原型 ===");
    println!("账号: {}", mask(&user));
    let (lo, hi) = zepp::step_range(min_step, max_step);
    println!("本时段步数区间: {} ~ {}", lo, hi);

    let result = zepp::run_once(&user, &password, min_step, max_step)?;
    println!(
        "设备: {} ({})",
        result.device.display_name, result.device.device_id
    );
    println!("写入步数: {}", result.step);
    match result.cloud_step {
        Some(cloud) if cloud == result.step as u64 => {
            println!("回读校验: {} ✓ 云端落库精确匹配", cloud)
        }
        Some(cloud) => println!(
            "回读校验: {} （与写入值 {} 不一致，可能被其他源覆盖）",
            cloud, result.step
        ),
        None => println!("回读校验: 无数据（接口未返回当日记录）"),
    }
    Ok(())
}

fn mask(user: &str) -> String {
    if user.len() <= 5 {
        return "***".to_string();
    }
    format!("{}***{}", &user[..3], &user[user.len() - 4..])
}
