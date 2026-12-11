//! 刷步执行器：把 zepp 核心链路（登录/查设备/提交/回读）串起来，
//! 接上 token 缓存避免重复登录，产出结构化结果供 UI 展示。

use chrono::Local;
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::config::{self, Account, AppConfig};
use crate::token_cache::{self, CachedToken, TokenMap};
use crate::zepp::{auth, device, step_range, submit};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountResult {
    pub user: String,
    pub success: bool,
    pub step: Option<u32>,
    pub cloud_step: Option<u64>,
    pub device: String,
    pub message: String,
    pub elapsed_ms: u64,
    /// 本次是否用了缓存 token（未重新登录）
    pub from_cache: bool,
}

/// 选定本次写入的步数：区间内随机，并对「同日已写入更多」做兜底。
/// 08:30 与 12:39 都被 0.6 下限拉到同一区间 [10800,15000]，
/// 中午随机到偏小值时会把云端总量覆盖成更小的数（用户看到步数倒退）。
/// 开启回读校验时先用云端当日值比较，保证只增不减。
fn pick_step(lo: u32, hi: u32, verify: bool, app_token: &str, user_id: &str) -> u32 {
    let base = rand::thread_rng().gen_range(lo..=hi);
    if !verify {
        return base;
    }
    match submit::read_today_steps(app_token, user_id) {
        Ok(Some(cur)) if cur.min(u32::MAX as u64) as u32 >= base => {
            let bump = rand::thread_rng().gen_range(150..=800u32);
            (cur.min(u32::MAX as u64) as u32).saturating_add(bump)
        }
        _ => base,
    }
}

/// 单次刷步的参数。从全局配置里拆出来：任务化之后这些值属于任务，不属于应用。
#[derive(Debug, Clone, Copy)]
pub struct StepParams {
    pub min_step: u32,
    pub max_step: u32,
    pub verify: bool,
}

/// 对单个账号刷一次。优先用缓存 token，失效则完整登录重试一次。
fn run_account(account: &Account, p: StepParams, tokens: &mut TokenMap) -> AccountResult {
    let started = Instant::now();
    let masked = config::mask_user(&account.user);
    let (lo, hi) = step_range(p.min_step, p.max_step);

    let cached = tokens.get(&account.user).cloned();
    let mut from_cache = false;

    // 第一路：尝试缓存 token（app_token 查设备成功即视为有效）
    let mut app_token = String::new();
    let mut user_id = String::new();
    let mut dev: Option<device::Device> = None;
    if let Some(c) = &cached
        && let Ok(Some(d)) = device::get_bound_device(&c.app_token, &c.user_id)
    {
        app_token = c.app_token.clone();
        user_id = c.user_id.clone();
        dev = Some(d);
        from_cache = true;
    }

    // 第二路：缓存不可用则完整登录
    if dev.is_none() {
        token_cache::invalidate(tokens, &account.user);
        match auth::login(&account.user, &account.password) {
            Ok(t) => {
                app_token = t.app_token;
                user_id = t.user_id;
                match device::get_bound_device(&app_token, &user_id) {
                    Ok(Some(d)) => dev = Some(d),
                    Ok(None) => {
                        return fail(&masked, started, "账号未绑定任何设备", from_cache);
                    }
                    Err(e) => {
                        return fail(
                            &masked,
                            started,
                            &format!("查询设备失败: {}", e),
                            from_cache,
                        );
                    }
                }
            }
            Err(e) => {
                return fail(&masked, started, &format!("登录失败: {}", e), from_cache);
            }
        }
    }

    // 两条路都失败时会提前 return，走到这里 dev 必然有值。但仍用解构而不是
    // unwrap：上面任何一处控制流改动都不该让一个本该「返回失败」的路径变成 panic，
    // 而 panic 在 execute() 里会毒化调用方的状态。
    let Some(dev) = dev else {
        return fail(&masked, started, "未取得绑定设备", from_cache);
    };
    let step = pick_step(lo, hi, p.verify, &app_token, &user_id);

    if let Err(e) = submit::post_step(step, &app_token, &user_id, &dev.device_id) {
        // 缓存 token 提交失败：清缓存、重新登录重试一次
        if from_cache {
            token_cache::invalidate(tokens, &account.user);
            tokens.remove(&account.user);
            return retry_fresh(account, p, tokens, started, &masked, lo, hi);
        }
        return fail(
            &masked,
            started,
            &format!("提交步数失败: {}", e),
            from_cache,
        );
    }

    // 更新缓存
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    tokens.insert(
        account.user.clone(),
        CachedToken {
            app_token: app_token.clone(),
            user_id: user_id.clone(),
            device_id: dev.device_id.clone(),
            device_name: dev.display_name.clone(),
            saved_at: now,
        },
    );

    let cloud = if p.verify {
        submit::read_today_steps(&tokens[&account.user].app_token, &user_id)
            .ok()
            .flatten()
    } else {
        None
    };

    let mut msg = format!("写入 {} 步 [success]", step);
    if let Some(c) = cloud {
        if c == step as u64 {
            msg.push_str(" · 回读校验通过");
        } else {
            msg.push_str(&format!(" · 回读 {}（与写入不一致，可能被其他源覆盖）", c));
        }
    }

    AccountResult {
        user: masked,
        success: true,
        step: Some(step),
        cloud_step: cloud,
        device: dev.display_name.clone(),
        message: msg,
        elapsed_ms: started.elapsed().as_millis() as u64,
        from_cache,
    }
}

/// 缓存 token 提交失败后的重新登录重试。
fn retry_fresh(
    account: &Account,
    p: StepParams,
    tokens: &mut TokenMap,
    started: Instant,
    masked: &str,
    lo: u32,
    hi: u32,
) -> AccountResult {
    let t = match auth::login(&account.user, &account.password) {
        Ok(t) => t,
        Err(e) => return fail(masked, started, &format!("重新登录失败: {}", e), false),
    };
    let dev = match device::get_bound_device(&t.app_token, &t.user_id) {
        Ok(Some(d)) => d,
        Ok(None) => return fail(masked, started, "账号未绑定任何设备", false),
        Err(e) => return fail(masked, started, &format!("查询设备失败: {}", e), false),
    };
    let step = pick_step(lo, hi, p.verify, &t.app_token, &t.user_id);
    if let Err(e) = submit::post_step(step, &t.app_token, &t.user_id, &dev.device_id) {
        return fail(masked, started, &format!("提交步数失败: {}", e), false);
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    tokens.insert(
        account.user.clone(),
        CachedToken {
            app_token: t.app_token.clone(),
            user_id: t.user_id.clone(),
            device_id: dev.device_id.clone(),
            device_name: dev.display_name.clone(),
            saved_at: now,
        },
    );
    let cloud = if p.verify {
        submit::read_today_steps(&t.app_token, &t.user_id)
            .ok()
            .flatten()
    } else {
        None
    };
    AccountResult {
        user: masked.to_string(),
        success: true,
        step: Some(step),
        cloud_step: cloud,
        device: dev.display_name.clone(),
        message: format!("写入 {} 步 [success] · 重新登录重试", step),
        elapsed_ms: started.elapsed().as_millis() as u64,
        from_cache: false,
    }
}

fn fail(masked: &str, started: Instant, message: &str, from_cache: bool) -> AccountResult {
    AccountResult {
        user: masked.to_string(),
        success: false,
        step: None,
        cloud_step: None,
        device: String::new(),
        message: message.to_string(),
        elapsed_ms: started.elapsed().as_millis() as u64,
        from_cache,
    }
}

/// 跑全部启用账号；账号之间间隔 sleep_gap_secs 降低 429 概率。
pub fn run_all(config: &AppConfig, p: StepParams, data_dir: &Path) -> Vec<AccountResult> {
    let mut tokens = token_cache::load(data_dir);
    let enabled: Vec<&Account> = config.accounts.iter().filter(|a| a.enabled).collect();
    let mut results = Vec::new();

    for (i, account) in enabled.iter().enumerate() {
        if i > 0 && config.sleep_gap_secs > 0 {
            thread::sleep(Duration::from_secs(config.sleep_gap_secs));
        }
        let r = run_account(account, p, &mut tokens);
        results.push(r);
    }

    // 无论成败都回写缓存（失效项已 invalidate）
    let _ = token_cache::save(data_dir, &tokens);
    results
}

/// 北京时间字符串，用于日志时间戳。
pub fn beijing_now() -> String {
    Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}
