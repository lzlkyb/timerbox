//! 刷步执行器：把 zepp 核心链路（登录/查设备/提交/回读）串起来，
//! 接上 token 缓存避免重复登录，产出结构化结果供 UI 展示。

use crate::readings::StepReading;
use chrono::{DateTime, Local, NaiveDateTime};
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::config::{self, Account, AppConfig, StepSettings};
use crate::token_cache::{self, CachedToken, TokenMap};
use crate::zepp::{auth, device, strategy::Decision, submit};

mod target;

pub use target::{decide, min_gap_block};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    /// 本次按规则跳过（已达上限等），不算失败
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skipped: bool,
}

/// 一次刷步所需的任务上下文。
#[derive(Debug, Clone)]
pub struct StepParams {
    pub settings: StepSettings,
    pub task_id: String,
    /// 计划时点（用于算「今日剩余次数」）
    pub times: Vec<String>,
    pub now: DateTime<Local>,
    /// 手动二次确认越过最小间隔
    pub force: bool,
}

impl StepParams {
    pub fn new(settings: StepSettings, task_id: &str, times: Vec<String>) -> Self {
        Self {
            settings,
            task_id: task_id.to_string(),
            times,
            now: Local::now(),
            force: false,
        }
    }
}

/// 读当日步数、按设置决策目标。返回 `Ok(Ok(target))`、`Ok(Err(Skip))` 或 `Err(Fail)`。
enum Chosen {
    Write(u32, StepReading),
    Skip(String),
}

fn choose_step(p: &StepParams, app_token: &str, user_id: &str) -> Result<Chosen, String> {
    let s = &p.settings;
    let mut reading = StepReading {
        business_day: submit::beijing_today(),
        ..Default::default()
    };
    let mut cur = None;
    if s.verify {
        reading.capture(submit::read_today_steps(app_token, user_id), beijing_now());
        cur = reading.before.and_then(|v| u32::try_from(v).ok());
    }
    let mut rng = rand::thread_rng();
    let decision = decide(s, &p.task_id, p.now, &p.times, cur, &mut |lo, hi| {
        rng.gen_range(lo..=hi.max(lo))
    });
    match decision {
        Decision::Target(t) => Ok(Chosen::Write(t, reading)),
        Decision::Skip(msg) => Ok(Chosen::Skip(msg)),
        Decision::Fail(msg) => Err(msg),
    }
}

/// 设备选择的失败分类：查询失败可能是 token 失效（值得重新登录再试）；
/// 绑定失败与指定设备缺失重试没有意义，直接失败。
enum DeviceError {
    Query(String),
    Bind(String),
    Missing(String),
    Unbound,
}

fn describe_device_error(e: anyhow::Error) -> DeviceError {
    if device::is_bind_failure(&e) {
        DeviceError::Bind(e.to_string())
    } else {
        DeviceError::Query(format!("查询设备失败: {e}"))
    }
}

/// 选定本次提交到哪台设备。`desired` 非空时只认这台，找不到直接失败、不回退。
fn select_device(
    app_token: &str,
    user_id: &str,
    auto_bind: bool,
    desired: &str,
) -> Result<device::Ensured, DeviceError> {
    let desired = desired.trim();
    if desired.is_empty() {
        return match device::ensure_bound_device(app_token, user_id, auto_bind) {
            Ok(Some(d)) => Ok(d),
            Ok(None) => Err(DeviceError::Unbound),
            Err(e) => Err(describe_device_error(e)),
        };
    }
    let list = device::list_devices(app_token, user_id, false).map_err(describe_device_error)?;
    match list.into_iter().find(|d| d.device_id == desired) {
        Some(d) => Ok(device::Ensured {
            device: d,
            auto_bound: false,
        }),
        None => Err(DeviceError::Missing(format!(
            "指定设备 {desired} 不在已绑定列表"
        ))),
    }
}

/// 对单个账号刷一次。优先用缓存 token，失效则完整登录重试一次。
fn run_account(account: &Account, p: &StepParams, tokens: &mut TokenMap) -> AccountResult {
    let started = Instant::now();
    let masked = config::mask_user(&account.user);
    let settings = &p.settings;

    let cached = tokens.get(&account.user).cloned();
    let mut from_cache = false;

    // 第一路：尝试缓存 token（app_token 查设备成功即视为有效）
    let mut app_token = String::new();
    let mut user_id = String::new();
    let mut dev: Option<device::Ensured> = None;
    if let Some(c) = &cached {
        match select_device(
            &c.app_token,
            &c.user_id,
            settings.auto_bind,
            &settings.device_id,
        ) {
            Ok(e) => {
                app_token = c.app_token.clone();
                // 历史缓存里 user_id 可能带 JSON 引号，提交与查询都用去掉引号的纯 ID
                user_id = c.user_id.trim().trim_matches('"').to_string();
                dev = Some(e);
                from_cache = true;
            }
            Err(DeviceError::Unbound) => {
                return fail(
                    &masked,
                    started,
                    "账号未绑定任何设备，且已关闭自动绑定测试设备",
                    from_cache,
                );
            }
            // 绑定失败与指定设备缺失不重试：重登一次会得到同样的结果
            Err(DeviceError::Bind(message)) | Err(DeviceError::Missing(message)) => {
                return fail(&masked, started, &message, from_cache);
            }
            // token 失效或查询失败：清缓存走完整登录
            Err(DeviceError::Query(_)) => {}
        }
    }

    // 第二路：缓存不可用则完整登录
    if dev.is_none() {
        token_cache::invalidate(tokens, &account.user);
        match auth::login(&account.user, &account.password) {
            Ok(t) => {
                app_token = t.app_token;
                user_id = t.user_id;
                match select_device(
                    &app_token,
                    &user_id,
                    settings.auto_bind,
                    &settings.device_id,
                ) {
                    Ok(e) => dev = Some(e),
                    Err(DeviceError::Unbound) => {
                        return fail(
                            &masked,
                            started,
                            "账号未绑定任何设备，且已关闭自动绑定测试设备",
                            from_cache,
                        );
                    }
                    Err(DeviceError::Bind(m) | DeviceError::Missing(m) | DeviceError::Query(m)) => {
                        return fail(&masked, started, &m, from_cache);
                    }
                }
            }
            Err(e) => {
                return fail(&masked, started, &format!("登录失败: {}", e), from_cache);
            }
        }
    }

    let Some(dev) = dev else {
        return fail(&masked, started, "未取得绑定设备", from_cache);
    };

    let (step, reading) = match choose_step(p, &app_token, &user_id) {
        Ok(Chosen::Write(step, reading)) => (step, reading),
        Ok(Chosen::Skip(msg)) => return skipped(&masked, started, &msg, from_cache, &dev.device),
        Err(msg) => return fail(&masked, started, &msg, from_cache),
    };

    if let Err(e) = submit::post_step(step, &app_token, &user_id, &dev.device.device_id) {
        // 缓存 token 提交失败：清缓存、重新登录重试一次
        if from_cache {
            token_cache::invalidate(tokens, &account.user);
            tokens.remove(&account.user);
            return retry_fresh(account, p, tokens, started, &masked);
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

    submitted(
        Written {
            account,
            step,
            reading,
            app_token: &app_token,
            user_id: &user_id,
            dev: &dev.device,
            from_cache,
            auto_bound: dev.auto_bound,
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

/// 回读默认次数与间隔（旧默认值，供未配置时兜底；实际取值见 [`readback_times`]）。
#[cfg(test)]
const READBACK_ATTEMPTS: u32 = 3;

/// 一次回读算不算对上。
fn judge(read: anyhow::Result<Option<u64>>, step: u32) -> Readback {
    match read {
        Ok(Some(cloud)) if cloud == u64::from(step) => Readback::Matched,
        Ok(Some(cloud)) => Readback::Mismatch(cloud),
        Ok(None) => Readback::Unreadable("云端没有返回当日数据".into()),
        Err(e) => Readback::Unreadable(e.to_string()),
    }
}

/// 回读若干次：有一次对上就算通过，都没对上按最后一次的结论算。
fn read_back(attempts: u32, delay: Duration, mut read: impl FnMut() -> Readback) -> Readback {
    let mut last = Readback::Unreadable("还没有回读".into());
    for attempt in 0..attempts.max(1) {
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

fn readback_times(p: &StepParams) -> (u32, Duration) {
    let s = &p.settings;
    (
        u32::from(s.readback_retries.clamp(1, 5)),
        Duration::from_secs(u64::from(s.readback_interval_secs.clamp(1, 10))),
    )
}

/// 提交成功之后的收尾，两路共用：记下 token 缓存、回读校验、组装结果。
fn submitted(
    w: Written<'_>,
    p: &StepParams,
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
    let (attempts, delay) = readback_times(p);
    // 没开校验就不回读：接口说成功就是成功
    let mut readback = p.settings.verify.then(|| {
        read_back(attempts, delay, || {
            judge(submit::read_today_steps(w.app_token, w.user_id), w.step)
        })
    });
    let mut step = w.step;
    let mut note_owned = String::new();
    // 回读对不上时按新目标补写一次（最多一次），再回读一次
    if let Some(Readback::Mismatch(cur)) = &readback
        && p.settings.repost_on_mismatch
        && let Ok(cur) = u32::try_from(*cur)
    {
        let s = &p.settings;
        let bump = rand::thread_rng().gen_range(s.inc_min..=s.inc_max.max(s.inc_min));
        let mut next = cur.saturating_add(bump);
        if s.daily_cap > 0 {
            next = next.min(s.daily_cap);
        }
        if next > cur {
            match submit::post_step(next, w.app_token, w.user_id, &w.dev.device_id) {
                Ok(()) => {
                    step = next;
                    note_owned = format!(" · 回读对不上，已补写为 {next} 步");
                    readback = Some(read_back(attempts, delay, || {
                        judge(submit::read_today_steps(w.app_token, w.user_id), next)
                    }));
                }
                Err(e) => note_owned = format!(" · 回读对不上，补写失败（{e}）"),
            }
        }
    }
    let masked = config::mask_user(&w.account.user);
    let mut note = String::new();
    if w.auto_bound {
        note.push_str(" · 已自动绑定测试设备");
    }
    note.push_str(w.note);
    note.push_str(&note_owned);
    let mut result = after_submit(
        &masked,
        started,
        step,
        &w.dev.display_name,
        w.from_cache,
        readback,
        &note,
    );
    let mut reading = w.reading;
    reading.after_at = p.settings.verify.then(beijing_now);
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
        skipped: false,
    }
}

/// 缓存 token 提交失败后的重新登录重试。
fn retry_fresh(
    account: &Account,
    p: &StepParams,
    tokens: &mut TokenMap,
    started: Instant,
    masked: &str,
) -> AccountResult {
    let t = match auth::login(&account.user, &account.password) {
        Ok(t) => t,
        Err(e) => return fail(masked, started, &format!("重新登录失败: {}", e), false),
    };
    let ensured = match select_device(
        &t.app_token,
        &t.user_id,
        p.settings.auto_bind,
        &p.settings.device_id,
    ) {
        Ok(e) => e,
        Err(DeviceError::Unbound) => {
            return fail(
                masked,
                started,
                "账号未绑定任何设备，且已关闭自动绑定测试设备",
                false,
            );
        }
        Err(DeviceError::Bind(m) | DeviceError::Missing(m) | DeviceError::Query(m)) => {
            return fail(masked, started, &m, false);
        }
    };
    let dev = ensured.device;
    let (step, reading) = match choose_step(p, &t.app_token, &t.user_id) {
        Ok(Chosen::Write(step, reading)) => (step, reading),
        Ok(Chosen::Skip(msg)) => return skipped(masked, started, &msg, false, &dev),
        Err(msg) => return fail(masked, started, &msg, false),
    };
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
        skipped: false,
    }
}

/// 按设置跳过写入（已达上限等）：不算失败，不计入失败通知。
fn skipped(
    masked: &str,
    started: Instant,
    message: &str,
    from_cache: bool,
    dev: &device::Device,
) -> AccountResult {
    AccountResult {
        user: masked.to_string(),
        success: false,
        step: None,
        cloud_step: None,
        reading: None,
        device: dev.display_name.clone(),
        message: format!("已跳过：{message}"),
        elapsed_ms: started.elapsed().as_millis() as u64,
        from_cache,
        skipped: true,
    }
}

/// 上次成功写入的时间（用于最小间隔）。读运行日志，任一成功结果即算。
pub fn last_success_time(data_dir: &Path, task_id: &str) -> Option<NaiveDateTime> {
    let records = crate::run_log::load(data_dir);
    for rec in &records {
        if rec.task_id != task_id {
            continue;
        }
        let success = rec.results.iter().any(|r| r.success)
            || rec.checkin.as_ref().is_some_and(|c| c.success() > 0);
        if success && let Ok(at) = NaiveDateTime::parse_from_str(&rec.time, "%Y-%m-%d %H:%M:%S") {
            return Some(at);
        }
    }
    None
}

/// 只跑任务绑定的那一个账号（一条刷步任务 = 一个账号）。
/// 绑定账号不存在或已停用时返回空列表：调用方在此之前应已用
/// [`crate::config::AppConfig::zepp_account_of`] 拦下并提示。
pub fn run_bound(
    config: &AppConfig,
    account_id: &str,
    p: &StepParams,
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
