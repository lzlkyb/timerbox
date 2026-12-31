//! 云端执行器：作业队列 + 按业务日去重 + 站点适配器。
//!
//! 每个业务日的每个计划时间点只建一个作业（唯一索引兜底）。作业状态：
//! `queued → running → done | failed | needs_auth | uncertain`，限流/临时故障退回 `queued`
//! 并带上下次执行时间。执行器按到期时间唤醒，最长 30 秒兜底，宕机重启后到点的作业会自动补上。
//!
//! 调用链里的硬规矩：提交前先在账本登记（见 [`crate::ledger`]），
//! 提交后结果不明只回查、不重发。

use crate::config::Config;
use crate::crypto::Keyring;
use crate::http;
use crate::models::TenantId;
use crate::{auth, credentials, newapi, zepp};
use anyhow::Result;
use chrono::Utc;
use chrono_tz::Tz;
pub use credentials::ZEPP_SUBJECT;
use serde::Serialize;
use serde_json::Value;
use sqlx::SqlitePool;
use std::sync::Arc;
use std::time::{Duration, Instant};

mod api;
mod apply;
#[cfg(test)]
mod burst_tests;
#[cfg(test)]
#[path = "多账号签到测试.rs"]
mod daily_tests;
mod dispatch;
mod job;
mod planner;
mod site_auth;
use dispatch::claim_due;
pub use dispatch::run_forever;
use planner::*;

pub use api::*;
use apply::*;
use job::*;

/// 一个业务日最多尝试几次（含首次）。限流退避算一次尝试。
pub const MAX_ATTEMPTS: i64 = 5;

/// 步数上限，与桌面端一致
pub const MAX_STEP_LIMIT: u32 = 100_000;

/// 同一轮最多同时执行几个作业。执行过程绝大部分时间在等对端站点回应（网络 I/O），
/// 并发能把「一个慢站点拖住整轮」的影响压到最小；上限同时压住对站点和 SQLite
/// 写锁的压力。
const MAX_CONCURRENCY: usize = 4;

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Job {
    #[serde(skip)]
    pub tenant_id: i64,
    /// 这个作业是哪台设备的任务。迁移前留下的行没有归属（`None`），不再执行。
    pub device_id: Option<i64>,
    pub id: String,
    pub task_local_id: String,
    pub kind: String,
    pub business_day: String,
    pub status: String,
    pub attempts: i64,
    pub run_at: i64,
    pub trigger: String,
    pub detail: String,
    pub updated_at: i64,
}

/// 适配器给出的结论。`detail` 会原样进运行记录，不能带任何凭据。
#[derive(Debug)]
pub enum Verdict {
    Done {
        detail: String,
        balance: Option<Value>,
    },
    ReadbackFailed {
        detail: String,
        balance: Value,
    },
    Already {
        balance: Option<Value>,
        detail: String,
    },
    Retry {
        after: i64,
        detail: String,
    },
    NeedsAuth {
        detail: String,
    },
    Failed {
        detail: String,
    },
    AuditPending {
        detail: String,
        balance: Value,
    },
    Uncertain {
        detail: String,
    },
    /// 作业排下了但任务已经不在可执行状态（停用 / 已删除）。不写运行记录、
    /// 不发通知 —— 这是用户的意图，不是一次失败。
    Skipped {
        detail: String,
    },
    /// 按任务规则跳过（已达单日上限、今日目标已达成、最小间隔未到等）。
    /// 写一条 `skipped` 运行记录（不算失败、不发失败通知），作业以 `done` 收尾。
    SkippedByRule {
        detail: String,
        balance: Option<Value>,
    },
}

pub fn status_label(status: &str) -> String {
    match status {
        "queued" => "排队中",
        "running" => "执行中",
        "done" => "已完成",
        "failed" => "失败",
        "needs_auth" => "需重新授权",
        "uncertain" => "结果待核实",
        other => other,
    }
    .to_string()
}

pub enum Trigger {
    Queued,
    AlreadyQueued,
    AlreadyDone,
    /// 套餐里今天的云端执行次数用完了
    QuotaFull,
    NotCloud,
    /// 会员到期降级后被服务端暂停，需续费或选择保留项
    Paused,
}

fn new_id() -> String {
    format!("{}{}", auth::random_token(8), Utc::now().timestamp_millis())
}

fn today_in(tz: &str) -> String {
    let tz: Tz = tz.parse().unwrap_or(chrono_tz::Asia::Shanghai);
    Utc::now().with_timezone(&tz).date_naive().to_string()
}

fn time_minutes(schedule: &Value) -> Vec<u32> {
    schedule["times"]
        .as_array()
        .map(|times| {
            times
                .iter()
                .filter_map(|v| v.as_str())
                .filter_map(minutes)
                .collect()
        })
        .unwrap_or_default()
}

fn minutes(s: &str) -> Option<u32> {
    let (h, m) = s.trim().split_once(':')?;
    let h = h.parse::<u32>().ok()?;
    let m = m.parse::<u32>().ok()?;
    (h < 24 && m < 60).then(|| h * 60 + m)
}

/// 一轮调度：补作业、回收僵死作业、执行到点的作业。返回本轮执行的作业数。
///
/// 取作业时跳过被封租户的：已经排下的作业原样留着，解封后接着跑，
/// 封禁期间不去碰站点、也不产生运行记录和通知。
///
/// 到点作业并发执行（见 [`MAX_CONCURRENCY`]）：一个站点慢或超时，
/// 不该把同一轮里其他租户的作业一起拖住。
pub async fn tick(pool: &SqlitePool, keys: &Keyring, cfg: &Config) -> Result<usize> {
    seed_due_jobs(pool).await?;
    reclaim_stale(pool).await?;
    let mut ran = 0;
    while ran < 8 {
        let batch = claim_due(pool, (8 - ran).min(MAX_CONCURRENCY)).await?;
        if batch.is_empty() {
            break;
        }
        ran += batch.len();
        let mut running = tokio::task::JoinSet::new();
        for job in batch {
            let (pool, keys, cfg) = (pool.clone(), keys.clone(), cfg.clone());
            running.spawn(async move {
                execute(&pool, &keys, &cfg, job).await;
            });
        }
        while let Some(result) = running.join_next().await {
            result?;
        }
    }
    Ok(ran)
}

/// 桌面端上传凭据时校验站点地址能否访问（只做地址检查，不发请求）。
pub async fn check_origin(origin: &str, allow_private: bool) -> Result<()> {
    let _ = http::client_for(origin, allow_private).await?;
    Ok(())
}

/// 运行记录保留站点原始单位。老版本只有扁平的 quota 或 steps。
pub fn balance_text(balance_json: Option<&str>) -> Option<String> {
    use crate::readings::{BalanceReading, StepReading, Unit};
    let v: Value = serde_json::from_str(balance_json?).ok()?;
    let mut parts = Vec::new();
    if let Ok(r) = serde_json::from_value::<StepReading>(v["reading"].clone()) {
        if let Some(before) = r.before {
            parts.push(format!(
                "执行前 {before} 步{}",
                stamp(r.before_at.as_deref())
            ));
        } else if r.before_at.is_some() {
            parts.push(
                if r.before_error {
                    "前值读取失败"
                } else {
                    "当日无前值"
                }
                .to_owned(),
            );
        }
        if let Some(steps) = v["steps"].as_u64() {
            parts.push(format!("回读 {steps} 步{}", stamp(r.after_at.as_deref())));
            if let Some(before) = r.before {
                if same_day(&r) {
                    parts.push(change("本次", before, steps, "步"));
                } else {
                    parts.push("跨日或日期不明，未计算变化".into());
                }
            }
        }
    } else if let Some(steps) = v["steps"].as_u64() {
        parts.push(format!("回读 {steps} 步"));
    } else if let Ok(b) = serde_json::from_value::<BalanceReading>(v["balance"].clone()) {
        let claimed = v["claimed"] == true;
        if let Some(amount) = &b.today_usd {
            parts.push(format!(
                "今日签到到账 USD {}",
                fmt_usd(amount.as_f64().unwrap_or_default())
            ));
        }
        if let Some(amount) = &b.month_usd {
            parts.push(format!(
                "本月签到 USD {}",
                fmt_usd(amount.as_f64().unwrap_or_default())
            ));
        }
        if let Some(amount) = &b.ledger_usd {
            parts.push(format!(
                "可查流水累计 USD {}",
                fmt_usd(amount.as_f64().unwrap_or_default())
            ));
        }
        if claimed && b.today_usd.is_none() && b.reward.is_none() && !b.delayed {
            parts.push("奖励数额未知".into());
        }
        if b.delayed {
            parts.push("积分延迟到账".into());
        }
        if let Some(reward) = b.reward {
            let unit = match reward.unit {
                Unit::Credit => "积分",
                Unit::Quota => "额度",
                Unit::Magicube => "魔粒",
            };
            parts.push(format!("获得 {} {unit}", reward.amount));
        }
        if let Some(value) = b.remaining_quota {
            parts.push(format!(
                "剩余 {} 额度{}",
                fmt_credit(value),
                stamp(b.after_at.as_deref())
            ));
        }
        if let Some(value) = b.available_magicubes {
            parts.push(format!(
                "可用 {} 魔粒{}",
                fmt_credit(value),
                stamp(b.after_at.as_deref())
            ));
        }
        if let Some(before) = b.before {
            parts.push(format!(
                "执行前余额 {} 额度{}",
                before.quota,
                stamp(b.before_at.as_deref())
            ));
        }
        if let Some(after) = b.after {
            if let Some(before) = b.before.filter(|before| before.per_unit == after.per_unit) {
                parts.push(change("余额", before.quota, after.quota, "额度"));
            }
            if (b.today_usd.is_some() || v["audit"] == true)
                && let Some(usd) = after.dollars()
            {
                parts.push(format!(
                    "剩余 USD {}{}",
                    fmt_usd(usd),
                    stamp(b.after_at.as_deref())
                ));
            } else {
                parts.push(format!(
                    "剩余 {} 额度{}",
                    after.quota,
                    stamp(b.after_at.as_deref())
                ));
            }
        }
        if claimed
            && b.after.is_none()
            && b.remaining_quota.is_none()
            && b.available_magicubes.is_none()
            && b.credits.is_none()
        {
            parts.push("执行后余额未获取".into());
        }
        if let Some(credits) = &b.credits {
            parts.push(format!(
                "剩余 {} 积分{}",
                fmt_credit(credits.remaining),
                stamp(Some(credits.at.as_str()))
            ));
        }
    } else if let Some(quota) = v["quota"].as_u64() {
        parts.push(format!("剩余 {quota} 额度"));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn stamp(at: Option<&str>) -> String {
    at.map(|t| format!("（{t}）")).unwrap_or_default()
}

/// 积分数值是浮点，最多保留两位小数并去掉多余的 0（100 不显示成 100.00）。
fn fmt_credit(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    if (rounded.fract()).abs() < f64::EPSILON {
        format!("{rounded:.0}")
    } else if (rounded * 10.0).fract().abs() < 1e-9 {
        format!("{rounded:.1}")
    } else {
        format!("{rounded:.2}")
    }
}

/// 美元金额统一两位小数，与桌面端和站点后台的显示口径一致。
fn fmt_usd(value: f64) -> String {
    format!("{value:.2}")
}

fn same_day(r: &crate::readings::StepReading) -> bool {
    r.business_day.len() == 10
        && [&r.before_at, &r.after_at]
            .iter()
            .all(|t| t.as_deref().is_some_and(|s| s.starts_with(&r.business_day)))
}

fn change(label: &str, before: u64, after: u64, unit: &str) -> String {
    let sign = if after < before { "净减" } else { "净增" };
    format!("{label}{sign} {} {unit}", after.abs_diff(before))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readings_keep_zero_and_suppress_cross_day_changes() {
        let mut v = serde_json::json!({"steps":12000,"reading":{"before":8400,"business_day":"2026-12-12","before_at":"2026-12-12 08:55:00","after_at":"2026-12-12 08:56:00"}});
        assert!(
            balance_text(Some(&v.to_string()))
                .unwrap()
                .contains("净增 3600 步")
        );
        v["reading"]["after_at"] = serde_json::json!("2026-12-13 00:00:00");
        assert!(!balance_text(Some(&v.to_string())).unwrap().contains("净增"));
        assert_eq!(
            balance_text(Some(r#"{"quota":0}"#)).as_deref(),
            Some("剩余 0 额度")
        );
        assert_eq!(balance_text(Some("bad")), None);
    }

    #[test]
    fn usd_amounts_stay_at_two_decimals() {
        let v = serde_json::json!({"claimed":true,"balance":{
            "today_usd":0.123456,"month_usd":25.859,"ledger_usd":8.0,
            "after":{"quota":3_000_000,"per_unit":500_000},"after_at":"2026-12-18 09:00:00"
        }});
        let text = balance_text(Some(&v.to_string())).unwrap();
        assert!(text.contains("今日签到到账 USD 0.12"), "{text}");
        assert!(text.contains("本月签到 USD 25.86"), "{text}");
        assert!(text.contains("可查流水累计 USD 8.00"), "{text}");
        assert!(text.contains("剩余 USD 6.00"), "{text}");
    }

    #[test]
    fn malformed_times_are_dropped() {
        let schedule =
            serde_json::json!({ "times": ["7:5", "25:00", "4294967295:00", "09:70", "", "08:30"] });
        assert_eq!(time_minutes(&schedule), vec![425, 510]);
        assert!(time_minutes(&serde_json::json!({"times":"09:00"})).is_empty());
    }
}
