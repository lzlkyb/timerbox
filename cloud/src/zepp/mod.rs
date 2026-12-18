//! Zepp Life 刷步（云端版）：从桌面端 `src-tauri/src/zepp` 移植，改成异步。
//!
//! 流程：账号密码换 access code → 换 app_token/user_id → 查/选绑定设备 → 读当日步数
//! （需要时）→ 按 [`strategy::StepSettings`] 算目标 → 写步数 → 回读校验。
//! 算法与桌面端、前端预览共用 `zepp_策略.rs`，三处同一套公式。
//!
//! 与站点签到不同：刷步是覆盖写，重复提交不会造成额外后果，所以不走去重账本，
//! 只靠作业的「一个任务一个业务日一行」保证一天一次。
//!
//! 域名是写死的常量（或运维在配置里改），不是租户输入，所以不需要 SSRF 检查。

use crate::config::{Config, ZeppEndpoints};
use crate::crypto::Keyring;
use crate::executor::Verdict;
use crate::models::TenantId;
use crate::readings::{StepReading, sample_time};
use anyhow::{Context, Result, anyhow};
use chrono::Timelike;
use rand::Rng;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sqlx::SqlitePool;
use std::time::Duration;

#[path = "../zepp_策略.rs"]
pub mod strategy;

mod cooldown;
mod egress;
mod login;
mod step;
mod token_cache;

pub use cooldown::ZeppCooldown;
pub use egress::{DIRECT, Egress, ZeppEgressConfig};
use login::*;
use step::*;
use strategy::{Decision, DecisionInput, StepMode, StepSettings};
/// 供密钥轮换重封 `zepp_tokens` 时复用同一份 aad
pub(crate) use token_cache::aad as token_aad;

const TEMPLATE: &str = include_str!("../zepp_data_template.txt");

const FAKE_DEVICE_ID: &str = "DA932FFFFE8816E7";

const UA_LOGIN: &str = "MiFit6.14.0 (M2007J1SC; Android 12; Density/2.75)";

const UA_MIFIT: &str = "MiFit6.14.0 (2211133C; Android 15; Density/2.75)";

/// 任务没带时区（旧快照）时的兜底时区，与旧行为一致。
const TZ: chrono_tz::Tz = chrono_tz::Asia::Shanghai;

fn normalize_user(user: &str) -> String {
    let u = user.trim();
    if u.contains('@') || u.starts_with("+86") {
        u.to_string()
    } else {
        format!("+86{}", u.trim_start_matches("+86"))
    }
}

/// 用固定密钥/IV 做 AES-128-CBC + PKCS#7，密钥来自华米 App 内置常量。
fn encrypt_login(plain: &[u8]) -> Result<Vec<u8>> {
    use aes::cipher::{BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
    type Enc = cbc::Encryptor<aes::Aes128>;
    let cipher = Enc::new(b"xeNtBVqzDc6tuNTh".into(), b"MAAAYAAAAAAAAABg".into());
    let mut buf = vec![0u8; plain.len() + 16];
    let n = cipher
        .encrypt_padded_b2b_mut::<Pkcs7>(plain, &mut buf)
        .map_err(|_| anyhow!("AES 加密失败"))?
        .len();
    buf.truncate(n);
    Ok(buf)
}

fn extract_param(location: &str, key: &str) -> Option<String> {
    let needle = format!("{}=", key);
    let rest = location.split(&needle).nth(1)?;
    let value = rest.split('&').next()?;
    (!value.is_empty()).then(|| value.to_string())
}

/// 旧口径区间（默认设置）。保留给旧调用方与回归测试；新逻辑统一用 [`strategy::step_bounds`]。
pub fn step_range(min_step: u32, max_step: u32, minutes: u32) -> (u32, u32) {
    let s = StepSettings {
        min_step,
        max_step,
        ramp_floor_pct: 60,
        ramp_end: "22:00".into(),
        ..Default::default()
    };
    strategy::step_bounds(&s, minutes)
}

/// 单个字段类型不对就回落默认值并记日志：一个可选字段写坏不该让整份凭据作废。
fn field<T: DeserializeOwned>(payload: &Value, key: &str, out: &mut T) {
    if let Some(v) = payload.get(key)
        && !v.is_null()
    {
        match serde_json::from_value::<T>(v.clone()) {
            Ok(parsed) => *out = parsed,
            Err(_) => tracing::warn!("刷步凭据参数 {key} 类型不对，按默认值处理"),
        }
    }
}

/// 从凭据 payload 解析整份步数设置。缺省字段严格等于旧行为（区间 18000–25000、
/// 回读开、自动绑设备、0.6 下限、22:00 满额、追加 150–800）。
pub fn settings_from_payload(payload: &Value) -> StepSettings {
    let mut s = StepSettings::default();
    field(payload, "min_step", &mut s.min_step);
    field(payload, "max_step", &mut s.max_step);
    field(payload, "verify", &mut s.verify);
    field(payload, "auto_bind", &mut s.auto_bind);
    field(payload, "step_mode", &mut s.step_mode);
    field(payload, "fixed_step", &mut s.fixed_step);
    field(payload, "segments", &mut s.segments);
    field(payload, "ramp_floor_pct", &mut s.ramp_floor_pct);
    field(payload, "ramp_end", &mut s.ramp_end);
    field(payload, "daily_cap", &mut s.daily_cap);
    field(payload, "inc_min", &mut s.inc_min);
    field(payload, "inc_max", &mut s.inc_max);
    field(payload, "keep_higher", &mut s.keep_higher);
    field(payload, "readback_retries", &mut s.readback_retries);
    field(
        payload,
        "readback_interval_secs",
        &mut s.readback_interval_secs,
    );
    field(payload, "repost_on_mismatch", &mut s.repost_on_mismatch);
    field(payload, "device_id", &mut s.device_id);
    field(payload, "min_gap_mins", &mut s.min_gap_mins);
    field(payload, "daily_swing_pct", &mut s.daily_swing_pct);
    field(payload, "daily_goal", &mut s.daily_goal);
    // 校验范围与桌面端 sanitize 一致：云端是最后一道闸，不信客户端夹过的值
    s.sanitize();
    s
}

/// 凭据里带的任务参数（解析后的步数设置）。
pub struct StepSpec {
    pub settings: StepSettings,
}

impl StepSpec {
    fn parse(payload: &Value) -> Result<Self> {
        Ok(Self {
            settings: settings_from_payload(payload),
        })
    }
}

/// 跑一次刷步需要的外部上下文。
pub struct RunInput<'a> {
    /// 已解密的凭据内容（账号密码 + 步数设置）
    pub payload: &'a Value,
    /// 任务时区的当天，用来写/读数据日期
    pub business_day: &'a str,
    /// 任务时区（IANA 名）；步数折算与分段按它算，旧快照缺省时退回上海
    pub timezone: &'a str,
    /// 任务时间表（`HH:MM`），用于 `daily_goal` 算今日剩余次数
    pub times: &'a [String],
    /// 任务在本机配置里的 id，用于每日浮动的稳定种子与最小间隔查询
    pub task_local_id: &'a str,
    /// 凭据主体（刷步账号标识；旧任务为 default）。登录令牌缓存按它隔离。
    pub cred_subject: &'a str,
    pub device_id: Option<i64>,
}

fn skipped_verdict(detail: String, reading: StepReading) -> Verdict {
    Verdict::SkippedByRule {
        detail,
        balance: Some(json!({ "skipped": true, "reading": reading })),
    }
}

/// 回读一次的结论。
enum Readback {
    Matched,
    Mismatch(u64),
    Unreadable(String),
}

async fn read_back(
    ep: &ZeppEndpoints,
    client: &reqwest::Client,
    tokens: &Tokens,
    day: &str,
    step: u32,
    attempts: u32,
    delay: Duration,
) -> Readback {
    let mut last = Readback::Unreadable("还没有回读".into());
    for attempt in 0..attempts.max(1) {
        if attempt > 0 {
            tokio::time::sleep(delay).await;
        }
        match read_today_steps(ep, client, tokens, day).await {
            Ok(Some(c)) if c == u64::from(step) => return Readback::Matched,
            Ok(Some(c)) => last = Readback::Mismatch(c),
            Ok(None) => last = Readback::Unreadable("云端没有返回当日数据".into()),
            Err(e) => last = Readback::Unreadable(e.to_string()),
        }
    }
    last
}

fn readback_failed(
    step: u32,
    note: &str,
    readback: Readback,
    actual: Option<u64>,
    reading: StepReading,
) -> Verdict {
    let detail = match readback {
        Readback::Mismatch(c) => {
            format!("写入 {step} 步{note}，回读为 {c} 步：对不上，可能被其它数据源覆盖")
        }
        Readback::Unreadable(e) => {
            format!("写入 {step} 步{note}，但回读失败（{e}），无法确认是否生效")
        }
        Readback::Matched => unreachable!("匹配不该走失败分支"),
    };
    Verdict::ReadbackFailed {
        balance: json!({"step":step,"steps":actual,"reading":reading}),
        detail,
    }
}

/// 跑一次刷步。
pub async fn run(
    pool: &SqlitePool,
    keys: &Keyring,
    cfg: &Config,
    tenant: TenantId,
    input: &RunInput<'_>,
) -> Result<Verdict> {
    let payload = input.payload;
    let username = payload["username"].as_str().unwrap_or_default().trim();
    let password = payload["password"].as_str().unwrap_or_default();
    if username.is_empty() || password.is_empty() {
        return Ok(Verdict::NeedsAuth {
            detail: "Zepp 账号或密码为空，请在桌面端重新开启云端执行".into(),
        });
    }
    let spec = StepSpec::parse(payload)?;
    let s = &spec.settings;
    let ep = &cfg.zepp;
    let tz: chrono_tz::Tz = input.timezone.parse().unwrap_or(TZ);
    let now = chrono::Utc::now().with_timezone(&tz);
    let minutes = now.hour() * 60 + now.minute();

    // 最小间隔：距本任务上次成功写入不足 N 分钟就跳过，不登录、不碰上游
    if s.min_gap_mins > 0
        && let Some(device) = input.device_id
    {
        let last: Option<i64> = sqlx::query_scalar(
            "SELECT MAX(created_at) FROM runs WHERE tenant_id = ? AND device_id = ? \
             AND task_local_id = ? AND outcome IN ('checked-in','already-checked-in')",
        )
        .bind(tenant.0)
        .bind(device)
        .bind(input.task_local_id)
        .fetch_one(pool)
        .await?;
        if let Some(last) = last {
            let mins = (chrono::Utc::now().timestamp() - last).max(0) / 60;
            if mins < i64::from(s.min_gap_mins) {
                return Ok(skipped_verdict(
                    format!(
                        "距上次成功写入仅 {mins} 分钟（最小间隔 {} 分钟），本次跳过",
                        s.min_gap_mins
                    ),
                    StepReading {
                        business_day: input.business_day.to_owned(),
                        ..Default::default()
                    },
                ));
            }
        }
    }

    // 按账号固定的出口：所有 Zepp 请求（登录、续取、刷步）都从同一个出口发出，
    // 冷却与登录互斥也按出口隔离。
    let egress = cfg
        .zepp_egresses
        .resolve(pool, tenant, input.device_id, input.cred_subject)
        .await?;
    tracing::debug!(
        tenant = tenant.0,
        task = input.task_local_id,
        egress = egress.id(),
        "Zepp 执行出口"
    );

    // 令牌优先用缓存；缓存没有才完整登录（登录受该出口的冷却与互斥保护）
    let target = LoginTarget {
        subject: input.cred_subject,
        device_id: input.device_id,
        username,
        password,
    };
    let acquired = acquire_tokens(pool, keys, cfg, tenant, &target, &egress).await?;
    let (tokens, from_cache) = match acquired {
        Acquired::Tokens { tokens, from_cache } => (tokens, from_cache),
        Acquired::Verdict(v) => return Ok(v),
    };
    let first = run_once(ep, egress.client(), &tokens, input, s, minutes).await;
    match first {
        Ok(verdict) => Ok(verdict),
        // 用着缓存的令牌却失败（查设备被拒、提交被拒）：令牌可能已失效。
        // 先用 login_token 轻量续取 app_token（不碰密码登录），续不到才完整登录后再跑一次。
        Err(err) if from_cache => {
            let reason = match &err {
                StepError::Device(e) | StepError::Other(e) => e,
            };
            tracing::warn!("Zepp 缓存令牌执行失败，续取或重新登录后重试: {reason}");
            if let Some(device_id) = input.device_id {
                let _ = token_cache::clear(pool, tenant, device_id, input.cred_subject).await;
            }
            let acquired =
                refresh_or_login(pool, keys, cfg, tenant, &target, &tokens, &egress).await?;
            let tokens = match acquired {
                Acquired::Tokens { tokens, .. } => tokens,
                Acquired::Verdict(v) => return Ok(v),
            };
            finish(run_once(ep, egress.client(), &tokens, input, s, minutes).await)
        }
        Err(err) => finish(Err(err)),
    }
}

/// 一次刷步尝试中途的失败：区分「查 / 绑设备失败」与其它错误，保持原有对外文案。
enum StepError {
    Device(anyhow::Error),
    Other(anyhow::Error),
}

/// 把 [`run_once`] 的结果落成对外结论：查 / 绑设备失败原本就是一条失败结论，
/// 其它错误照旧向上抛（执行器记为内部错误）。
fn finish(result: std::result::Result<Verdict, StepError>) -> Result<Verdict> {
    match result {
        Ok(verdict) => Ok(verdict),
        Err(StepError::Device(e)) => Ok(Verdict::Failed {
            detail: format!("查询或绑定测试设备失败：{e}"),
        }),
        Err(StepError::Other(e)) => Err(e),
    }
}

/// 拿着令牌把这一轮刷步跑完：查 / 绑设备 → 算目标步数 → 提交 → 回读校验。
async fn run_once(
    ep: &ZeppEndpoints,
    client: &reqwest::Client,
    tokens: &Tokens,
    input: &RunInput<'_>,
    s: &StepSettings,
    minutes: u32,
) -> std::result::Result<Verdict, StepError> {
    let device = match ensure_bound_device(ep, client, tokens, s.auto_bind, &s.device_id).await {
        Ok(d) => d,
        Err(e) => return Err(StepError::Device(e)),
    };
    let Some((device_id, device_name, auto_bound)) = device else {
        return Ok(Verdict::Failed {
            detail: "账号未绑定任何设备，且已关闭自动绑定测试设备".into(),
        });
    };

    // 需要当日现值时才回读：区间模式开启校验也读，是因为 keep_higher 要看现值
    let mut reading = StepReading {
        business_day: input.business_day.to_owned(),
        ..Default::default()
    };
    let mut cur = None;
    if s.verify {
        reading.capture(
            read_today_steps(ep, client, tokens, input.business_day).await,
            sample_time(),
        );
        cur = reading.before.and_then(|v| u32::try_from(v).ok());
    }
    let swing = if s.daily_goal > 0 || s.step_mode != StepMode::Range {
        1.0
    } else {
        strategy::swing_factor(s.daily_swing_pct, input.task_local_id, input.business_day)
    };
    let decision_input = DecisionInput {
        settings: s,
        minutes,
        current: if s.verify { cur } else { None },
        planned_remaining: strategy::remaining_slots(input.times, minutes),
        swing,
    };
    // OsRng 可以跨 await 持有（线程本地 RNG 不行，会让后台任务变成 !Send）
    let mut rng = rand::rngs::OsRng;
    let decision = {
        let mut roll = |lo: u32, hi: u32| rng.gen_range(lo..=hi.max(lo));
        strategy::decide(&decision_input, &mut roll)
    };
    let step = match decision {
        Decision::Target(t) => t,
        Decision::Skip(msg) => {
            return Ok(skipped_verdict(
                format!("{msg} · 设备 {device_name}"),
                reading,
            ));
        }
        Decision::Fail(msg) => {
            return Ok(Verdict::Failed { detail: msg });
        }
    };
    let mut note = if auto_bound {
        format!(" · 设备 {device_name}（已自动绑定测试设备）")
    } else {
        format!(" · 设备 {device_name}")
    };
    post_step(ep, client, step, tokens, &device_id, input.business_day)
        .await
        .map_err(StepError::Other)?;

    if !s.verify {
        return Ok(Verdict::Done {
            detail: format!("已提交 {step} 步{note} · 未校验"),
            balance: Some(json!({"step":step,"reading":reading})),
        });
    }

    let attempts = u32::from(s.readback_retries.clamp(1, 5));
    let delay = Duration::from_secs(u64::from(s.readback_interval_secs.clamp(1, 10)));
    let mut step = step;
    let mut readback = read_back(
        ep,
        client,
        tokens,
        input.business_day,
        step,
        attempts,
        delay,
    )
    .await;
    // 回读对不上时按新目标补写一次（最多一次），再回读
    if let Readback::Mismatch(cur_step) = &readback
        && s.repost_on_mismatch
        && let Ok(cur_step) = u32::try_from(*cur_step)
    {
        let bump = rng.gen_range(s.inc_min..=s.inc_max.max(s.inc_min));
        let mut next = cur_step.saturating_add(bump);
        if s.daily_cap > 0 {
            next = next.min(s.daily_cap);
        }
        if next > cur_step {
            match post_step(ep, client, next, tokens, &device_id, input.business_day).await {
                Ok(()) => {
                    step = next;
                    note.push_str(&format!(" · 回读对不上，已补写为 {next} 步"));
                    readback = read_back(
                        ep,
                        client,
                        tokens,
                        input.business_day,
                        step,
                        attempts,
                        delay,
                    )
                    .await;
                }
                Err(e) => note.push_str(&format!(" · 回读对不上，补写失败（{e}）")),
            }
        }
    }
    reading.after_at = Some(sample_time());
    // 最后一次回读到的数值（用于回执里展示「回读为 N 步」）
    let actual = match &readback {
        Readback::Mismatch(c) => Some(*c),
        _ => None,
    };
    match readback {
        Readback::Matched => Ok(Verdict::Done {
            detail: format!("写入 {step} 步{note} · 回读校验通过"),
            balance: Some(json!({ "steps": step, "step": step, "reading": reading })),
        }),
        other => Ok(readback_failed(step, &note, other, actual, reading)),
    }
}

#[cfg(test)]
mod tests;
