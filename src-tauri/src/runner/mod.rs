//! 刷步执行器：把 zepp 核心链路（登录/查设备/提交/回读）串起来，
//! 接上 token 缓存避免重复登录，产出结构化结果供 UI 展示。

use crate::readings::StepReading;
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reading: Option<StepReading>,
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
fn pick_step(lo: u32, hi: u32, verify: bool, app_token: &str, user_id: &str) -> (u32, StepReading) {
    let mut reading = StepReading {
        business_day: submit::beijing_today(),
        ..Default::default()
    };
    let base = rand::thread_rng().gen_range(lo..=hi);
    if !verify {
        return (base, reading);
    }
    reading.capture(submit::read_today_steps(app_token, user_id), beijing_now());
    let target = match reading.before {
        Some(cur) if cur.min(u32::MAX as u64) as u32 >= base => {
            let bump = rand::thread_rng().gen_range(150..=800u32);
            (cur.min(u32::MAX as u64) as u32).saturating_add(bump)
        }
        _ => base,
    };
    (target, reading)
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
    let (step, reading) = pick_step(lo, hi, p.verify, &app_token, &user_id);

    if let Err(e) = submit::post_step(step, &app_token, &user_id, &dev.device_id) {
        // 缓存 token 提交失败：清缓存、重新登录重试一次
        if from_cache {
            token_cache::invalidate(tokens, &account.user);
            tokens.remove(&account.user);
            return retry_fresh(account, p, tokens, started, &masked, lo, hi);
        }
        return AccountResult {
            step: Some(step),
            reading: Some(reading),
            ..fail(
                &masked,
                started,
                &format!("提交步数失败: {}", e),
                from_cache,
            )
        };
    }

    // 记缓存、回读校验：两路（缓存 token、重新登录重试）提交成功后的收尾是同一套
    submitted(
        Written {
            account,
            step,
            reading,
            app_token: &app_token,
            user_id: &user_id,
            dev: &dev,
            from_cache,
            note: "",
        },
        p,
        tokens,
        started,
    )
}

/// 一笔已经提交成功的写入：两路收尾时要用的东西。
struct Written<'a> {
    account: &'a Account,
    step: u32,
    reading: StepReading,
    app_token: &'a str,
    user_id: &'a str,
    dev: &'a device::Device,
    from_cache: bool,
    /// 接在文案末尾（重试那一路写「重新登录重试」）
    note: &'a str,
}

/// 回读一次的结论。
#[derive(Debug, PartialEq, Eq)]
enum Readback {
    Matched,
    Mismatch(u64),
    Unreadable(String),
}

/// 回读最多试几次、隔多久。写完立刻读，云端的汇总偶尔慢半拍，会读到写入前的旧值；
/// 多等一两拍能免掉一批「其实写进去了」的误报。
const READBACK_ATTEMPTS: u32 = 3;
const READBACK_DELAY: Duration = Duration::from_secs(1);

/// 一次回读算不算对上。
fn judge(read: anyhow::Result<Option<u64>>, step: u32) -> Readback {
    match read {
        Ok(Some(cloud)) if cloud == u64::from(step) => Readback::Matched,
        Ok(Some(cloud)) => Readback::Mismatch(cloud),
        Ok(None) => Readback::Unreadable("云端没有返回当日数据".into()),
        Err(e) => Readback::Unreadable(e.to_string()),
    }
}

/// 回读几次：有一次对上就算通过，都没对上按最后一次的结论算。
fn read_back(delay: Duration, mut read: impl FnMut() -> Readback) -> Readback {
    let mut last = Readback::Unreadable("还没有回读".into());
    for attempt in 0..READBACK_ATTEMPTS {
        if attempt > 0 {
            thread::sleep(delay);
        }
        last = read();
        if last == Readback::Matched {
            break;
        }
    }
    last
}

/// 提交成功之后的收尾，两路共用：记下 token 缓存、回读校验、组装结果。
fn submitted(
    w: Written<'_>,
    p: StepParams,
    tokens: &mut TokenMap,
    started: Instant,
) -> AccountResult {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    tokens.insert(
        w.account.user.clone(),
        CachedToken {
            app_token: w.app_token.to_string(),
            user_id: w.user_id.to_string(),
            device_id: w.dev.device_id.clone(),
            device_name: w.dev.display_name.clone(),
            saved_at: now,
        },
    );
    // 没开校验就不回读：接口说成功就是成功
    let readback = p.verify.then(|| {
        read_back(READBACK_DELAY, || {
            judge(submit::read_today_steps(w.app_token, w.user_id), w.step)
        })
    });
    let masked = config::mask_user(&w.account.user);
    let mut result = after_submit(
        &masked,
        started,
        w.step,
        &w.dev.display_name,
        w.from_cache,
        readback,
        w.note,
    );
    let mut reading = w.reading;
    reading.after_at = p.verify.then(beijing_now);
    result.reading = Some(reading);
    result
}

/// 按回读结论定成败。`None` = 没开校验。
///
/// 开了校验，接口回 200 就不算数了：对不上是失败，读不回来也是失败 ——
/// 没能确认的写入不能报成功（README「写入回读」）。
fn after_submit(
    masked: &str,
    started: Instant,
    step: u32,
    device: &str,
    from_cache: bool,
    readback: Option<Readback>,
    note: &str,
) -> AccountResult {
    let (success, cloud, message) = match readback {
        None => (true, None, format!("写入 {step} 步 [success]{note}")),
        Some(Readback::Matched) => (
            true,
            Some(u64::from(step)),
            format!("写入 {step} 步 [success] · 回读校验通过{note}"),
        ),
        Some(Readback::Mismatch(cloud)) => (
            false,
            Some(cloud),
            format!(
                "写入 {step} 步，回读为 {cloud} 步：对不上，按失败处理（可能被其它数据源覆盖）{note}"
            ),
        ),
        Some(Readback::Unreadable(error)) => (
            false,
            None,
            format!("写入 {step} 步，但回读失败（{error}），无法确认是否生效，按失败处理{note}"),
        ),
    };
    AccountResult {
        user: masked.to_string(),
        success,
        step: Some(step),
        cloud_step: cloud,
        reading: None,
        device: device.to_string(),
        message,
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
    let (step, reading) = pick_step(lo, hi, p.verify, &t.app_token, &t.user_id);
    if let Err(e) = submit::post_step(step, &t.app_token, &t.user_id, &dev.device_id) {
        return AccountResult {
            step: Some(step),
            reading: Some(reading),
            ..fail(masked, started, &format!("提交步数失败: {}", e), false)
        };
    }
    // 这一路同样要回读：换了 token 重新提交的写入，不会比第一路更可信
    submitted(
        Written {
            account,
            step,
            reading,
            app_token: &t.app_token,
            user_id: &t.user_id,
            dev: &dev,
            from_cache: false,
            note: " · 重新登录重试",
        },
        p,
        tokens,
        started,
    )
}

fn fail(masked: &str, started: Instant, message: &str, from_cache: bool) -> AccountResult {
    AccountResult {
        user: masked.to_string(),
        success: false,
        step: None,
        cloud_step: None,
        reading: None,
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

#[cfg(test)]
mod tests;
