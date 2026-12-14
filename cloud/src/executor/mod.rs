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
use tokio::sync::Semaphore;

mod api;
mod apply;
#[cfg(test)]
#[path = "多账号签到测试.rs"]
mod daily_tests;
mod job;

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
    /// 作业排下了但任务已经不在可执行状态（停用 / 已删除）。不写运行记录、
    /// 不发通知 —— 这是用户的意图，不是一次失败。
    Skipped {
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
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// 已经到点的时间点里最晚的那个（当天的分钟数）。
///
/// 服务重启时可能一次错过好几个时间点，只补最近一次 —— 历史时间点不重放，
/// 否则会连跑几次、白耗套餐配额。
fn due_slot(schedule: &Value, now_min: u32) -> Option<u32> {
    time_minutes(schedule)
        .into_iter()
        .filter(|m| *m <= now_min)
        .max()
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

    // 先把认领做完再并发执行：认领是 WHERE status = 'queued' 的条件更新，
    // 逐条串行才看得见别人的结果，不会把同一个作业交给两个执行者。
    let mut claimed = Vec::with_capacity(due.len());
    for job in due {
        let rows = sqlx::query(
            "UPDATE cloud_jobs SET status = 'running', attempts = attempts + 1, updated_at = ? \
             WHERE id = ? AND status = 'queued'",
        )
        .bind(Utc::now().timestamp())
        .bind(&job.id)
        .execute(pool)
        .await?
        .rows_affected();
        if rows == 1 {
            claimed.push(job);
        }
    }
    let ran = claimed.len();
    if ran == 0 {
        return Ok(0);
    }

    let permits = Arc::new(Semaphore::new(MAX_CONCURRENCY));
    let mut running = tokio::task::JoinSet::new();
    for job in claimed {
        let permit = permits
            .clone()
            .acquire_owned()
            .await
            .expect("信号量不会关闭");
        let pool = pool.clone();
        let keys = keys.clone();
        let cfg = cfg.clone();
        running.spawn(async move {
            // 许可跟着任务走到这里才释放：在跑数永远不超过 MAX_CONCURRENCY
            let _permit = permit;
            execute(&pool, &keys, &cfg, job).await;
        });
    }
    while let Some(finished) = running.join_next().await {
        if let Err(e) = finished {
            // execute 自己吞掉错误；走到这里说明任务 panic 或被取消
            tracing::error!("作业执行任务异常退出: {e}");
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 多个时间点：取「已到点里最晚的那个」，不是最早的那个（早的那个会一直
    /// 占位，让后面的时间点永远轮不到）。
    #[test]
    fn due_slot_is_the_latest_passed_time() {
        let schedule = serde_json::json!({ "times": ["21:00", "09:00"] });
        assert_eq!(due_slot(&schedule, 8 * 60), None, "还没到第一个时间点");
        assert_eq!(due_slot(&schedule, 9 * 60), Some(540));
        assert_eq!(due_slot(&schedule, 15 * 60), Some(540), "下一个点还没到");
        assert_eq!(due_slot(&schedule, 21 * 60), Some(1260));
        assert_eq!(
            due_slot(&schedule, 23 * 60),
            Some(1260),
            "错过多个点只补最近一个"
        );
    }

    #[test]
    fn malformed_times_are_dropped() {
        let schedule = serde_json::json!({ "times": ["7:5", "25:00", "09:70", "", "08:30"] });
        assert_eq!(time_minutes(&schedule), vec![425, 510]);
        assert_eq!(due_slot(&serde_json::json!({}), 1440), None);
        assert_eq!(
            due_slot(&serde_json::json!({ "times": "09:00" }), 1440),
            None
        );
    }
}
