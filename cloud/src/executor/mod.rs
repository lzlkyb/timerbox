//! 云端执行器：作业队列 + 按业务日去重 + 站点适配器。
//!
//! 一个任务在一个业务日只有一个作业（唯一索引兜底）。作业状态：
//! `queued → running → done | failed | needs_auth | uncertain`，限流/临时故障退回 `queued`
//! 并带上下次执行时间。执行器每 30 秒醒一次，宕机重启后到点的作业会自动补上。
//!
//! 调用链里的硬规矩：提交前先在账本登记（见 [`crate::ledger`]），
//! 提交后结果不明只回查、不重发。

use crate::config::Config;
use crate::crypto::Keyring;
use crate::http;
use crate::models::TenantId;
use crate::{auth, credentials, newapi, zepp};
use anyhow::Result;
use chrono::{Datelike, Timelike, Utc};
use chrono_tz::Tz;
pub use credentials::ZEPP_SUBJECT;
use serde::Serialize;
use serde_json::Value;
use sqlx::SqlitePool;
use std::sync::Arc;
use std::time::{Duration, Instant};

mod api;
mod apply;
mod job;
#[cfg(test)]
#[path = "多账号签到测试.rs"]
mod daily_tests;

pub use api::*;
use apply::*;
use job::*;

/// 一个业务日最多尝试几次（含首次）。限流退避算一次尝试。
pub const MAX_ATTEMPTS: i64 = 5;

/// 步数上限，与桌面端一致
pub const MAX_STEP_LIMIT: u32 = 100_000;

#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct Job {
    #[serde(skip)]
    pub tenant_id: i64,
    /// 这个作业是哪台设备的任务。迁移前留下的行没有归属（`None`），不再执行。
    #[serde(skip)]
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
    Already {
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
    Uncertain {
        detail: String,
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
}

fn new_id() -> String {
    format!("{}{}", auth::random_token(8), Utc::now().timestamp_millis())
}

fn today_in(tz: &str) -> String {
    let tz: Tz = tz.parse().unwrap_or(chrono_tz::Asia::Shanghai);
    Utc::now().with_timezone(&tz).date_naive().to_string()
}

fn first_time_minutes(schedule: &Value) -> Option<u32> {
    schedule["times"]
        .as_array()?
        .iter()
        .filter_map(|v| v.as_str())
        .filter_map(|s| {
            let (h, m) = s.trim().split_once(':')?;
            Some(h.parse::<u32>().ok()? * 60 + m.parse::<u32>().ok()?)
        })
        .min()
}

/// 一轮调度：补作业、回收僵死作业、执行到点的作业。返回本轮执行的作业数。
///
/// 取作业时跳过被封租户的：已经排下的作业原样留着，解封后接着跑，
/// 封禁期间不去碰站点、也不产生运行记录和通知。
pub async fn tick(pool: &SqlitePool, keys: &Keyring, cfg: &Config) -> Result<usize> {
    seed_due_jobs(pool).await?;
    reclaim_stale(pool).await?;
    let now = Utc::now().timestamp();
    let due: Vec<Job> = sqlx::query_as(
        "SELECT tenant_id, device_id, id, task_local_id, kind, business_day, status, attempts, \
                run_at, trigger, detail, updated_at \
         FROM cloud_jobs WHERE status = 'queued' AND run_at <= ? AND device_id IS NOT NULL \
           AND tenant_id IN (SELECT id FROM tenants WHERE status = 'active') \
         ORDER BY run_at LIMIT 8",
    )
    .bind(now)
    .fetch_all(pool)
    .await?;

    let mut ran = 0;
    for job in due {
        let claimed = sqlx::query(
            "UPDATE cloud_jobs SET status = 'running', attempts = attempts + 1, updated_at = ? \
             WHERE id = ? AND status = 'queued'",
        )
        .bind(Utc::now().timestamp())
        .bind(&job.id)
        .execute(pool)
        .await?
        .rows_affected();
        if claimed != 1 {
            continue;
        }
        ran += 1;
        execute(pool, keys, cfg, job).await;
    }
    Ok(ran)
}

/// 桌面端上传凭据时校验站点地址能否访问（只做地址检查，不发请求）。
pub async fn check_origin(origin: &str, allow_private: bool) -> Result<()> {
    let _ = http::client_for(origin, allow_private).await?;
    Ok(())
}

/// 看板用的 JSON 片段：余额格式化交给前端/模板，这里只透传。
pub fn balance_text(balance_json: Option<&str>) -> Option<String> {
    let v: Value = serde_json::from_str(balance_json?).ok()?;
    let quota = v["quota"].as_f64()?;
    let per_unit = v["per_unit"]
        .as_f64()
        .filter(|p| *p > 0.0)
        .unwrap_or(500_000.0);
    Some(format!("{:.2}", quota / per_unit))
}
