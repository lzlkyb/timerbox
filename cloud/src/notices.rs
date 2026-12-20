//! 站内通知：会员开通、赠送、兑换码到账、到期提醒等给用户看的消息（方案 §3.8 / §9.3）。
//!
//! 表见 `0021_user_notices.sql`。与 0004 的 `notifications`（邮件/Webhook 出站队列）分开：
//! 这里只入库不投递，由客户端在云端中心与通知记录里展示。
//!
//! 幂等：`dedup` 非空时同租户同 dedup 只保留一条（`INSERT OR IGNORE`），
//! 任务重试、结算重放不会刷出重复通知。

use anyhow::Result;
use sqlx::SqlitePool;

use crate::models::TenantId;

/// 通知条数与未读数。
#[derive(Debug, Clone, Copy, serde::Serialize, Default)]
pub struct NoticeCounts {
    pub total: i64,
    pub unread: i64,
}

#[derive(Debug, Clone, sqlx::FromRow, serde::Serialize)]
pub struct NoticeRow {
    pub id: i64,
    pub kind: String,
    pub title: String,
    pub body: String,
    pub created_at: i64,
    pub read_at: Option<i64>,
}

/// 写一条站内通知。`dedup` 为空表示每次都插；非空时同租户重复写会被忽略。
pub async fn create(
    pool: &SqlitePool,
    tenant: i64,
    kind: &str,
    dedup: &str,
    title: &str,
    body: &str,
    now: i64,
) -> Result<i64> {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO user_notices (tenant_id, kind, dedup, title, body, created_at) \
         VALUES (?, ?, ?, ?, ?, ?) \
         ON CONFLICT(tenant_id, dedup) WHERE dedup <> '' DO NOTHING \
         RETURNING id",
    )
    .bind(tenant)
    .bind(kind)
    .bind(dedup)
    .bind(title)
    .bind(body)
    .bind(now)
    .fetch_optional(pool)
    .await?
    .unwrap_or(0);
    if id == 0 {
        // 已存在：返回原记录 id，调用方（例如事务后的通知）无需关心是否首次写入
        let existing: Option<i64> =
            sqlx::query_scalar("SELECT id FROM user_notices WHERE tenant_id = ? AND dedup = ?")
                .bind(tenant)
                .bind(dedup)
                .fetch_optional(pool)
                .await?;
        return Ok(existing.unwrap_or(0));
    }
    Ok(id)
}

/// 某租户的通知记录，新到旧，最多 `limit` 条。
pub async fn list(pool: &SqlitePool, tenant: TenantId, limit: i64) -> Result<Vec<NoticeRow>> {
    let rows = sqlx::query_as::<_, NoticeRow>(
        "SELECT id, kind, title, body, created_at, read_at FROM user_notices \
         WHERE tenant_id = ? ORDER BY created_at DESC, id DESC LIMIT ?",
    )
    .bind(tenant.0)
    .bind(limit.clamp(1, 200))
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

pub async fn counts(pool: &SqlitePool, tenant: i64) -> Result<NoticeCounts> {
    let (total, unread): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COALESCE(SUM(CASE WHEN read_at IS NULL THEN 1 ELSE 0 END), 0) \
         FROM user_notices WHERE tenant_id = ?",
    )
    .bind(tenant)
    .fetch_one(pool)
    .await?;
    Ok(NoticeCounts { total, unread })
}

/// 标记一条已读（只能标自己的通知）。返回是否确实改动了记录。
pub async fn mark_read(pool: &SqlitePool, tenant: TenantId, id: i64, now: i64) -> Result<bool> {
    let n = sqlx::query(
        "UPDATE user_notices SET read_at = ? WHERE id = ? AND tenant_id = ? AND read_at IS NULL",
    )
    .bind(now)
    .bind(id)
    .bind(tenant.0)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n > 0)
}

/// 全部标为已读。返回本次改动条数。
pub async fn mark_all_read(pool: &SqlitePool, tenant: TenantId, now: i64) -> Result<u64> {
    let n =
        sqlx::query("UPDATE user_notices SET read_at = ? WHERE tenant_id = ? AND read_at IS NULL")
            .bind(now)
            .bind(tenant.0)
            .execute(pool)
            .await?
            .rows_affected();
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dedup_keeps_one_notice_per_tenant() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::db::connect(&dir.path().join("n.db")).await.unwrap();
        let tenant: i64 = sqlx::query_scalar(
            "INSERT INTO tenants (email,password_hash,plan,created_at) VALUES ('n@example.com','x','free',0) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let a = create(&pool, tenant, "membership", "gift:1", "标题", "正文", 100)
            .await
            .unwrap();
        let b = create(&pool, tenant, "membership", "gift:1", "标题", "正文", 100)
            .await
            .unwrap();
        assert_eq!(a, b, "同 dedup 只保留一条并返回原 id");
        // 空 dedup 每次都插
        create(&pool, tenant, "membership", "", "t", "b", 101)
            .await
            .unwrap();
        create(&pool, tenant, "membership", "", "t", "b", 102)
            .await
            .unwrap();
        let c = counts(&pool, tenant).await.unwrap();
        assert_eq!((c.total, c.unread), (3, 3));
        let id = TenantId(tenant);
        assert!(mark_read(&pool, id, a, 200).await.unwrap());
        assert!(!mark_read(&pool, id, a, 201).await.unwrap());
        assert_eq!(mark_all_read(&pool, id, 202).await.unwrap(), 2);
        assert_eq!(counts(&pool, tenant).await.unwrap().unread, 0);
    }
}
