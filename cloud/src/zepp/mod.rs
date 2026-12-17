//! Zepp Life 刷步（云端版）：从桌面端 `src-tauri/src/zepp` 移植，改成异步。
//!
//! 五步：账号密码换 access code → 换 app_token/user_id → 查绑定设备 → 写步数 → 回读校验。
//! 接口与固定参数都来自抓包，和桌面端保持一致；改任何一处前先看桌面端的注释。
//!
//! 与站点签到不同：刷步是覆盖写，重复提交不会造成额外后果，所以不走去重账本，
//! 只靠作业的「一个任务一个业务日一行」保证一天一次。
//!
//! 域名是写死的常量（或运维在配置里改），不是租户输入，所以不需要 SSRF 检查。

use crate::config::{Config, ZeppEndpoints};
use crate::executor::{MAX_STEP_LIMIT, Verdict};
use crate::models::TenantId;
use crate::readings::{StepReading, sample_time};
use anyhow::{Context, Result, anyhow};
use chrono::{Timelike, Utc};
use rand::Rng;
use serde_json::{Value, json};
use sqlx::SqlitePool;
use std::sync::OnceLock;
use std::time::Duration;

mod login;
mod step;

use login::*;
use step::*;

const TEMPLATE: &str = include_str!("../zepp_data_template.txt");

const FAKE_DEVICE_ID: &str = "DA932FFFFE8816E7";

const UA_LOGIN: &str = "MiFit6.14.0 (M2007J1SC; Android 12; Density/2.75)";

const UA_MIFIT: &str = "MiFit6.14.0 (2211133C; Android 15; Density/2.75)";

const TZ: chrono_tz::Tz = chrono_tz::Asia::Shanghai;

fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            // 登录接口靠 303 的 Location 头传 code，必须禁止自动跟随
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .build()
            .expect("创建 HTTP 客户端")
    })
}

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

/// 步数区间：按北京时间当天时刻算比例，下限 0.6；min > max 时自动交换。
pub fn step_range(min_step: u32, max_step: u32, minutes: u32) -> (u32, u32) {
    let (base_lo, base_hi) = if min_step <= max_step {
        (min_step, max_step)
    } else {
        (max_step, min_step)
    };
    let rate = (f64::from(minutes) / (22.0 * 60.0)).clamp(0.6, 1.0);
    let lo = (rate * f64::from(base_lo)) as u32;
    let hi = (rate * f64::from(base_hi)) as u32;
    if lo > hi { (hi, lo) } else { (lo, hi) }
}

/// 凭据里带的任务参数：桌面上这个任务的步数区间与是否回读。
pub struct StepSpec {
    pub min_step: u32,
    pub max_step: u32,
    pub verify: bool,
    /// 账号从未绑定过设备时，自动绑定一个虚拟测试设备再提交
    pub auto_bind: bool,
}

impl StepSpec {
    fn parse(payload: &Value) -> Result<Self> {
        let min_step = payload["min_step"].as_u64().unwrap_or(18_000) as u32;
        let max_step = payload["max_step"].as_u64().unwrap_or(25_000) as u32;
        Ok(Self {
            min_step: min_step.min(MAX_STEP_LIMIT),
            max_step: max_step.min(MAX_STEP_LIMIT),
            verify: payload["verify"].as_bool().unwrap_or(true),
            auto_bind: payload["auto_bind"].as_bool().unwrap_or(true),
        })
    }
}

/// 跑一次刷步。`business_day` 是任务时区的当天，用来写数据日期。
pub async fn run(
    _pool: &SqlitePool,
    cfg: &Config,
    _tenant: TenantId,
    payload: &Value,
    business_day: &str,
) -> Result<Verdict> {
    let username = payload["username"].as_str().unwrap_or_default().trim();
    let password = payload["password"].as_str().unwrap_or_default();
    if username.is_empty() || password.is_empty() {
        return Ok(Verdict::NeedsAuth {
            detail: "Zepp 账号或密码为空，请在桌面端重新开启云端执行".into(),
        });
    }
    let spec = StepSpec::parse(payload)?;
    let ep = &cfg.zepp;
    let code = login_access_token(ep, username, password).await;
    let code = match code {
        Ok(c) => c,
        Err(e) if e.to_string().contains("登录失败") => {
            return Ok(Verdict::NeedsAuth {
                detail: format!("Zepp 登录被拒绝：{e}"),
            });
        }
        Err(e) => {
            return Ok(Verdict::Retry {
                after: 1800,
                detail: format!("Zepp 登录没成功：{e}"),
            });
        }
    };
    let tokens = match grant_login_tokens(ep, &code, username).await {
        Ok(t) => t,
        Err(e) => {
            return Ok(Verdict::Retry {
                after: 1800,
                detail: format!("Zepp 客户端登录失败：{e}"),
            });
        }
    };
    let device = match ensure_bound_device(ep, &tokens, spec.auto_bind).await {
        Ok(d) => d,
        Err(e) => {
            return Ok(Verdict::Failed {
                detail: format!("查询或绑定测试设备失败：{e}"),
            });
        }
    };
    let Some((device_id, device_name, auto_bound)) = device else {
        return Ok(Verdict::Failed {
            detail: "账号未绑定任何设备，且已关闭自动绑定测试设备".into(),
        });
    };

    let now = Utc::now().with_timezone(&TZ);
    let minutes = now.hour() * 60 + now.minute();
    let (lo, hi) = step_range(spec.min_step, spec.max_step, minutes);
    // OsRng 可以跨 await 持有（线程本地 RNG 不行，会让后台任务变成 !Send）
    let mut rng = rand::rngs::OsRng;
    let base = rng.gen_range(lo..=hi);
    // 回读模式下如果云端当天已经有步数，在它的基础上加一点，而不是覆盖
    let mut reading = StepReading {
        business_day: business_day.to_owned(),
        ..Default::default()
    };
    let step = if spec.verify {
        reading.capture(
            read_today_steps(ep, &tokens, business_day).await,
            sample_time(),
        );
        match reading.before.filter(|c| *c >= u64::from(base)) {
            Some(c) => u32::try_from(c + rng.gen_range(150u64..=800)).unwrap_or(base),
            None => base,
        }
    } else {
        base
    };
    let note = if auto_bound {
        format!(" · 设备 {device_name}（已自动绑定测试设备）")
    } else {
        format!(" · 设备 {device_name}")
    };
    post_step(ep, step, &tokens, &device_id, business_day).await?;

    if !spec.verify {
        return Ok(Verdict::Done {
            detail: format!("已提交 {step} 步{note} · 未校验"),
            balance: Some(json!({"step":step,"reading":reading})),
        });
    }
    let mut cloud_step = None;
    let mut actual = None;
    for attempt in 0..3 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let read = read_today_steps(ep, &tokens, business_day).await;
        actual = read.as_ref().ok().copied().flatten();
        reading.after_at = Some(sample_time());
        match read {
            Ok(Some(c)) if c == u64::from(step) => {
                return Ok(Verdict::Done {
                    detail: format!("写入 {step} 步{note} · 回读校验通过"),
                    balance: Some(json!({ "steps": c, "step":step,"reading":reading })),
                });
            }
            Ok(Some(c)) => cloud_step = Some(c.to_string()),
            Ok(None) => cloud_step = Some("读不到".into()),
            Err(e) => cloud_step = Some(e.to_string()),
        }
    }
    Ok(Verdict::ReadbackFailed {
        balance: json!({"step":step,"steps":actual,"reading":reading}),
        detail: match cloud_step {
            Some(c) if c.chars().all(|ch| ch.is_ascii_digit()) => {
                format!("写入 {step} 步{note}，回读为 {c} 步：对不上，可能被其它数据源覆盖")
            }
            Some(e) => format!("写入 {step} 步{note}，但回读失败（{e}），无法确认是否生效"),
            None => format!("写入 {step} 步{note}，回读结果未知"),
        },
    })
}

#[cfg(test)]
mod tests;
