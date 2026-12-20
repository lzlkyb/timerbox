//! 设备：配对、令牌认证、任务快照、命令队列。
//!
//! 设备令牌只以哈希入库；`last_seen_at` 最多每 60 秒更新一次（见 [`authenticate`]）。
//! 所有查询都带 `tenant_id`，
//! 令牌只能读自己租户的数据 —— 与 [`crate::repo::TenantRepo`] 同一口径。

use crate::auth::{normalize_code, random_token, token_hash};
use crate::models::{Command, CommandRow, Device, TenantId};
use anyhow::{Context, Result, bail};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

mod command;
mod pairing;
mod snapshot;

pub use command::*;
pub use pairing::*;
pub use snapshot::*;

/// 已认证的设备。
#[derive(Debug, Clone)]
pub struct DeviceAuth {
    pub tenant: TenantId,
    pub device_id: i64,
    pub name: String,
}

/// 配对：一次性短码换长期设备令牌。
pub async fn pair(pool: &SqlitePool, code: &str, device_name: &str) -> Result<Option<Paired>> {
    let code = normalize_code(code);
    if code.len() != 8 {
        return Ok(None);
    }
    let name = clean_device_name(device_name)?;
    let now = Utc::now().timestamp();
    let token = random_token(32);

    let mut tx = pool.begin().await?;
    let row: Option<(i64, i64, i64)> = sqlx::query_as(
        "SELECT c.tenant_id, c.expires_at, (SELECT COUNT(*) FROM devices d WHERE d.tenant_id = c.tenant_id) \
         FROM pairing_codes c WHERE c.code_hash = ? AND c.used_at IS NULL",
    )
    .bind(token_hash(&code))
    .fetch_optional(&mut *tx)
    .await?;
    let Some((tenant_id, expires_at, current_devices)) = row else {
        return Ok(None);
    };
    if expires_at < now {
        return Ok(None);
    }
    // 套餐设备上限（方案 §3.2）：已经达到上限时拒绝新设备配对；灰度开关关闭时不拦截
    let lim = crate::membership::effective_limits_in(&mut tx, TenantId(tenant_id), now).await?;
    let device_gate = crate::membership::enabled_in(&mut tx)
        .await
        .unwrap_or(false);
    if device_gate && current_devices + 1 > lim.devices {
        let err = crate::quota::QuotaExceeded {
            code: "cloud_device_limit_reached",
            error: format!(
                "绑定设备已达当前套餐上限（{} 台），可移除不用的设备或升级会员",
                lim.devices
            ),
            used: current_devices,
            limit: lim.devices,
            required_tier: crate::membership::effective_tier_in(&mut tx, TenantId(tenant_id), now)
                .await
                .map(crate::quota::next_paid_tier)
                .unwrap_or("starter"),
        };
        return Err(anyhow::Error::new(err));
    }
    let row: Option<(i64, i64)> = sqlx::query_as(
        "SELECT tenant_id, expires_at FROM pairing_codes WHERE code_hash = ? AND used_at IS NULL",
    )
    .bind(token_hash(&code))
    .fetch_optional(&mut *tx)
    .await?;
    let Some((tenant_id, expires_at)) = row else {
        return Ok(None);
    };
    if expires_at < now {
        return Ok(None);
    }
    let email: Option<(String,)> = sqlx::query_as("SELECT email FROM tenants WHERE id = ?")
        .bind(tenant_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((email,)) = email else {
        return Ok(None);
    };
    let used =
        sqlx::query("UPDATE pairing_codes SET used_at = ? WHERE code_hash = ? AND used_at IS NULL")
            .bind(now)
            .bind(token_hash(&code))
            .execute(&mut *tx)
            .await?;
    if used.rows_affected() != 1 {
        return Ok(None);
    }
    let inserted = sqlx::query(
        "INSERT INTO devices (tenant_id, name, token_hash, created_at) VALUES (?, ?, ?, ?)",
    )
    .bind(tenant_id)
    .bind(&name)
    .bind(token_hash(&token))
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(Paired {
        auth: DeviceAuth {
            tenant: TenantId(tenant_id),
            device_id: inserted.last_insert_rowid(),
            name,
        },
        token,
        email,
    }))
}

/// `last_seen_at` 最多每 60 秒写一次：桌面端每 30 秒心跳一次，SQLite 只有一个写者，
/// 少一次写入就少一次全库写锁排队。
const LAST_SEEN_WRITE_SECS: i64 = 60;

/// 认设备令牌。顺带节流更新 `last_seen_at`（吊销后这里查不到，令牌立刻失效）。
pub async fn authenticate(pool: &SqlitePool, token: &str) -> Result<Option<DeviceAuth>> {
    let now = Utc::now().timestamp();
    let row: Option<(i64, i64, String, Option<i64>)> = sqlx::query_as(
        "SELECT d.tenant_id, d.id, d.name, d.last_seen_at FROM devices d \
         JOIN tenants t ON t.id = d.tenant_id \
         WHERE d.token_hash = ? AND t.status = 'active'",
    )
    .bind(token_hash(token))
    .fetch_optional(pool)
    .await?;
    let Some((tenant_id, device_id, name, last_seen)) = row else {
        return Ok(None);
    };
    if last_seen.is_none_or(|t| now - t >= LAST_SEEN_WRITE_SECS) {
        sqlx::query("UPDATE devices SET last_seen_at = ? WHERE id = ? AND tenant_id = ?")
            .bind(now)
            .bind(device_id)
            .bind(tenant_id)
            .execute(pool)
            .await?;
    }
    Ok(Some(DeviceAuth {
        tenant: TenantId(tenant_id),
        device_id,
        name,
    }))
}

fn clean_device_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Ok("这台电脑".into());
    }
    if name.chars().count() > 40 {
        bail!("设备名太长");
    }
    if name.chars().any(char::is_control) {
        bail!("设备名不能带控制字符");
    }
    Ok(name.to_string())
}

fn uuid_like() -> String {
    // 只需要唯一，不需要标准 UUID
    format!("{}{}", random_token(8), Utc::now().timestamp_millis())
}

/// 桌面端拉云端执行结果用（M3 起有数据）。
///
/// `detail` / `account` 是后加的可选信息：旧桌面端忽略未知字段，
/// 新桌面端据此在执行日志里直接显示失败原因（不再让人去云端网页看）。
/// 都是 `runs` 表已有列，无迁移；`detail` 不含凭据，与网页看板、桌面云端中心同源。
#[derive(Debug, Clone, Serialize)]
pub struct RunItem {
    pub id: String,
    pub task_local_id: String,
    pub outcome: String,
    pub created_at: i64,
    pub business_day: String,
    pub readings: Option<serde_json::Value>,
    pub detail: String,
    pub account: Option<String>,
}

/// `runs` 表里拉给桌面端的那一行（与 [`RunItem`] 一一对应，`balance_json` 转成 `readings`）。
#[derive(sqlx::FromRow)]
struct RunRow {
    id: String,
    task_local_id: String,
    outcome: String,
    created_at: i64,
    business_day: String,
    balance_json: Option<String>,
    detail: String,
    account: Option<String>,
}

/// 桌面端拉云端执行结果用。按发生先后从旧到新给，条数上限内先给旧的：
/// 桌面端把游标挪到这批的最后一条再取，离线期间攒下的结果就能一批批补齐。
/// 反过来「新的在前」会把游标直接推到最新，更早的那段就永远取不到了。
pub async fn runs_since(
    pool: &SqlitePool,
    tenant: TenantId,
    device: i64,
    since: i64,
    limit: i64,
) -> Result<Vec<RunItem>> {
    // 按设备取：同一账号下两台电脑可能有同名任务，桌面端只该看到自己那台的记录。
    let rows: Vec<RunRow> = sqlx::query_as(
        "SELECT id, task_local_id, outcome, created_at, business_day, balance_json, detail, \
                account FROM runs \
         WHERE tenant_id = ? AND device_id = ? AND created_at > ? \
         ORDER BY created_at, rowid LIMIT ?",
    )
    .bind(tenant.0)
    .bind(device)
    .bind(since)
    .bind(limit.clamp(1, 200))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| RunItem {
            business_day: row.business_day,
            readings: row.balance_json.and_then(|s| serde_json::from_str(&s).ok()),
            id: row.id,
            task_local_id: row.task_local_id,
            outcome: row.outcome,
            created_at: row.created_at,
            detail: row.detail,
            account: row.account,
        })
        .collect())
}

/// 供测试与执行器使用：租户下所有设备的任务（含设备名）。
pub async fn tenant_tasks_with_device(
    pool: &SqlitePool,
    tenant: TenantId,
) -> Result<Vec<(String, String, String)>> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT t.local_id, t.executor, d.name FROM tasks t JOIN devices d ON d.id = t.device_id \
         WHERE t.tenant_id = ?",
    )
    .bind(tenant.0)
    .fetch_all(pool)
    .await
    .context("读任务镜像失败")?;
    Ok(rows)
}
