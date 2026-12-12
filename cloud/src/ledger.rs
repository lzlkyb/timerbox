//! 业务日账本：同一租户、站点、账号、签到项、业务日只提交一次。
//!
//! 状态机：`Fresh`（刚登记）→ 提交 → `done`；提交后结果不明 → `uncertain`，
//! 下次只回查状态、绝不重复提交。登记与提交分开，进程在提交后崩溃也不会重跑。

use anyhow::Result;
use sqlx::SqlitePool;

use crate::models::TenantId;

pub struct ClaimKey<'a> {
    pub site: &'a str,
    pub account: &'a str,
    pub item: &'a str,
    pub day: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// 新登记成功，可以提交
    Fresh,
    /// 另一笔正在进行，本次不提交
    InFlight,
    /// 今天已经完成
    Done,
    /// 上次提交后结果不明，只能回查
    Uncertain,
}

/// 提交前登记。已经处理过的格子会告诉调用方接下来该怎么做。
pub async fn begin(pool: &SqlitePool, tenant: TenantId, key: &ClaimKey<'_>) -> Result<Slot> {
    let now = chrono::Utc::now().timestamp();
    let inserted = sqlx::query(
        "INSERT OR IGNORE INTO claims (tenant_id, site, account, item, day, state, updated_at) \
         VALUES (?, ?, ?, ?, ?, 'submitting', ?)",
    )
    .bind(tenant.0)
    .bind(key.site)
    .bind(key.account)
    .bind(key.item)
    .bind(key.day)
    .bind(now)
    .execute(pool)
    .await?;
    if inserted.rows_affected() == 1 {
        return Ok(Slot::Fresh);
    }
    let (state, updated_at): (String, i64) = sqlx::query_as(
        "SELECT state, updated_at FROM claims \
         WHERE tenant_id = ? AND site = ? AND account = ? AND item = ? AND day = ?",
    )
    .bind(tenant.0)
    .bind(key.site)
    .bind(key.account)
    .bind(key.item)
    .bind(key.day)
    .fetch_one(pool)
    .await?;
    Ok(match state.as_str() {
        "done" => Slot::Done,
        "uncertain" => Slot::Uncertain,
        _ if now - updated_at > 600 => {
            // 卡在 submitting 超过 10 分钟：多半是提交后进程挂了，按结果不明处理
            mark_uncertain(pool, tenant, key).await?;
            Slot::Uncertain
        }
        _ => Slot::InFlight,
    })
}

pub async fn settle(pool: &SqlitePool, tenant: TenantId, key: &ClaimKey<'_>) -> Result<()> {
    set_state(pool, tenant, key, "done").await
}

pub async fn mark_uncertain(pool: &SqlitePool, tenant: TenantId, key: &ClaimKey<'_>) -> Result<()> {
    set_state(pool, tenant, key, "uncertain").await
}

/// 确定没有提交成功（限流、鉴权失败、请求没发出去）：删掉登记，下次还能再来。
pub async fn abort(pool: &SqlitePool, tenant: TenantId, key: &ClaimKey<'_>) -> Result<()> {
    sqlx::query(
        "DELETE FROM claims \
         WHERE tenant_id = ? AND site = ? AND account = ? AND item = ? AND day = ?",
    )
    .bind(tenant.0)
    .bind(key.site)
    .bind(key.account)
    .bind(key.item)
    .bind(key.day)
    .execute(pool)
    .await?;
    Ok(())
}

async fn set_state(
    pool: &SqlitePool,
    tenant: TenantId,
    key: &ClaimKey<'_>,
    state: &str,
) -> Result<()> {
    sqlx::query(
        "UPDATE claims SET state = ?, updated_at = ? \
         WHERE tenant_id = ? AND site = ? AND account = ? AND item = ? AND day = ?",
    )
    .bind(state)
    .bind(chrono::Utc::now().timestamp())
    .bind(tenant.0)
    .bind(key.site)
    .bind(key.account)
    .bind(key.item)
    .bind(key.day)
    .execute(pool)
    .await?;
    Ok(())
}
