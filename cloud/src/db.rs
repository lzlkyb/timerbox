//! SQLite 连接与迁移。WAL + 外键 + busy_timeout：小规模多租户够用。

use anyhow::Result;
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use std::path::Path;
use std::time::Duration;

pub async fn connect(path: &Path) -> Result<SqlitePool> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let opts = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(Duration::from_secs(5))
        .foreign_keys(true)
        // 负数是 KiB：页缓存 4 MB（默认 2 MB），临时表/排序留在内存里不落盘
        .pragma("cache_size", "-4000")
        .pragma("temp_store", "MEMORY");
    let pool = SqlitePoolOptions::new()
        // 4 个并发作业 + Web 请求 + 后台通知各有连接可拿，别让它们互相排队
        .max_connections(8)
        .connect_with(opts)
        .await?;
    run_migrations(&pool).await?;
    // 套餐展示表：幂等写入默认档位；管理员手改过的行不覆盖。
    if let Err(e) = crate::membership::seed_plans(&pool).await {
        tracing::warn!("写入默认套餐定义失败: {e:#}");
    }
    Ok(pool)
}

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

pub async fn run_migrations(pool: &SqlitePool) -> Result<()> {
    MIGRATOR.run(pool).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 迁移必须能在一个空库上反复跑（启动每次都跑），且表都在。
    #[tokio::test]
    async fn migrations_are_idempotent_and_create_the_tenant_tables() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let pool = connect(&path).await.unwrap();
        run_migrations(&pool).await.unwrap();

        for table in [
            "tenants",
            "sessions",
            "invites",
            "devices",
            "tasks",
            "credentials",
            "claims",
            "runs",
            "channels",
            "registration_mail_sends",
        ] {
            let got: (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?",
            )
            .bind(table)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(got.0, 1, "缺表 {table}");
        }
    }
}
