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
    /// 账号从未绑定过设备时，自动绑定一个虚拟测试设备再提交（否则微信/支付宝不同步）
    pub auto_bind: bool,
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
    let mut auto_bound = false;
    if let Some(c) = &cached {
        match device::ensure_bound_device(&c.app_token, &c.user_id, p.auto_bind) {
            Ok(Some(e)) => {
                app_token = c.app_token.clone();
                // 历史缓存里 user_id 可能带 JSON 引号，提交与查询都用去掉引号的纯 ID
                user_id = c.user_id.trim().trim_matches('"').to_string();
                auto_bound = e.auto_bound;
                dev = Some(e.device);
                from_cache = true;
            }
            Ok(None) => {
                return fail(
                    &masked,
                    started,
                    "账号未绑定任何设备，且已关闭自动绑定测试设备",
                    from_cache,
                );
            }
            // 绑定失败不重试：不能因为缓存路径出错就重新登录再绑一次
            Err(e) if device::is_bind_failure(&e) => {
                return fail(&masked, started, &e.to_string(), from_cache);
            }
            // token 失效或查询失败：清缓存走完整登录
            Err(_) => {}
        }
    }

    // 第二路：缓存不可用则完整登录
    if dev.is_none() {
        token_cache::invalidate(tokens, &account.user);
        match auth::login(&account.user, &account.password) {
            Ok(t) => {
                app_token = t.app_token;
                user_id = t.user_id;
                match device::ensure_bound_device(&app_token, &user_id, p.auto_bind) {
                    Ok(Some(e)) => {
                        auto_bound = e.auto_bound;
                        dev = Some(e.device);
                    }
                    Ok(None) => {
                        return fail(
                            &masked,
                            started,
                            "账号未绑定任何设备，且已关闭自动绑定测试设备",
                            from_cache,
                        );
                    }
                    Err(e) => {
                        let message = if device::is_bind_failure(&e) {
                            e.to_string()
                        } else {
                            format!("查询设备失败: {e}")
                        };
                        return fail(&masked, started, &message, from_cache);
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
            auto_bound,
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
    /// 本次是不是刚自动绑定了虚拟测试设备（只在首次刷步发生）
    auto_bound: bool,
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
    let mut note = String::new();
    if w.auto_bound {
        note.push_str(" · 已自动绑定测试设备");
    }
    note.push_str(w.note);
    let mut result = after_submit(
        &masked,
        started,
        w.step,
        &w.dev.display_name,
        w.from_cache,
        readback,
        &note,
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
    let ensured = match device::ensure_bound_device(&t.app_token, &t.user_id, p.auto_bind) {
        Ok(Some(e)) => e,
        Ok(None) => {
            return fail(
                masked,
                started,
                "账号未绑定任何设备，且已关闭自动绑定测试设备",
                false,
            );
        }
        Err(e) if device::is_bind_failure(&e) => {
            return fail(masked, started, &e.to_string(), false);
        }
        Err(e) => return fail(masked, started, &format!("查询设备失败: {}", e), false),
    };
    let dev = ensured.device;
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
            auto_bound: ensured.auto_bound,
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

/// 只跑任务绑定的那一个账号（一条刷步任务 = 一个账号）。
/// 绑定账号不存在或已停用时返回空列表：调用方在此之前应已用
/// [`crate::config::AppConfig::zepp_account_of`] 拦下并提示。
pub fn run_bound(
    config: &AppConfig,
    account_id: &str,
    p: StepParams,
    data_dir: &Path,
) -> Vec<AccountResult> {
    let Some(account) = config
        .accounts
        .iter()
        .find(|a| a.id == account_id.trim() && a.enabled)
    else {
        return Vec::new();
    };
    let mut tokens = token_cache::load(data_dir);
    let result = run_account(account, p, &mut tokens);
    // 无论成败都回写缓存（失效项已 invalidate）
    let _ = token_cache::save(data_dir, &tokens);
    vec![result]
}

/// 北京时间字符串，用于日志时间戳。
pub fn beijing_now() -> String {
    Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

#[cfg(test)]
mod tests;
