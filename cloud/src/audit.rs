//! 审计日志：谁在什么时候做了什么。只记动作与脱敏详情，不记任何凭据明文。

use anyhow::Result;
use sqlx::SqlitePool;

use crate::models::TenantId;

pub async fn record(
    pool: &SqlitePool,
    tenant: Option<TenantId>,
    actor: &str,
    action: &str,
    detail: &str,
) -> Result<()> {
    let detail: String = detail.chars().take(300).collect();
    let actor: String = actor.chars().take(120).collect();
    sqlx::query("INSERT INTO audit (tenant_id, at, actor, action, detail) VALUES (?, ?, ?, ?, ?)")
        .bind(tenant.map(|t| t.0))
        .bind(chrono::Utc::now().timestamp())
        .bind(actor)
        .bind(action)
        .bind(detail)
        .execute(pool)
        .await?;
    Ok(())
}

#[derive(Debug, Clone, sqlx::FromRow, serde::Serialize)]
pub struct AuditRow {
    pub tenant_id: Option<i64>,
    pub at: i64,
    pub actor: String,
    pub action: String,
    pub detail: String,
}

/// 某个租户自己的审计记录（凭据导出、撤销、删除等）。
pub async fn for_tenant(pool: &SqlitePool, tenant: TenantId, limit: i64) -> Result<Vec<AuditRow>> {
    let rows = sqlx::query_as::<_, AuditRow>(
        "SELECT tenant_id, at, actor, action, detail FROM audit \
         WHERE tenant_id = ? ORDER BY at DESC, id DESC LIMIT ?",
    )
    .bind(tenant.0)
    .bind(limit.clamp(1, 200))
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// 管理端看全站最近的审计。
pub async fn recent(pool: &SqlitePool, limit: i64) -> Result<Vec<AuditRow>> {
    let rows = sqlx::query_as::<_, AuditRow>(
        "SELECT tenant_id, at, actor, action, detail FROM audit ORDER BY at DESC, id DESC LIMIT ?",
    )
    .bind(limit.clamp(1, 500))
    .fetch_all(pool)
    .await?;
    Ok(rows)
}
