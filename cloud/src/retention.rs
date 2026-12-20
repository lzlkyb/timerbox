//! 数据保留：定期删过期行，避免 runs / cloud_jobs / notifications / audit 无限增长。
//!
//! 线上 SQLite 单文件、只有一个写者：批量删小批多次，批间让出调度，
//! 不在一次事务里锁住写锁让正常请求排队。

use anyhow::Result;
use sqlx::SqlitePool;
use std::sync::Arc;
use std::time::Duration;

use crate::state::AppState;

const DAY: i64 = 86_400;
/// 运行记录、云端作业留 90 天；通知 30 天；审计与去重账本 180 天；命令 30 天。
const RULES: &[(&str, &str, i64)] = &[
    ("runs", "created_at", 90 * DAY),
    ("cloud_jobs", "created_at", 90 * DAY),
    ("cloud_usage_reservations", "reserved_at", 90 * DAY),
    ("notifications", "created_at", 30 * DAY),
    ("audit", "at", 180 * DAY),
    ("claims", "updated_at", 180 * DAY),
    ("commands", "created_at", 30 * DAY),
    // 会话 / 验证码 / 配对码过期即无用，顺带清掉
    ("sessions", "expires_at", 0),
    ("email_codes", "expires_at", 0),
    ("pairing_codes", "expires_at", 0),
];

const PRUNE_BATCH: i64 = 1000;
pub(crate) const CLEANUP_INTERVAL_SECS: u64 = 6 * 3600;

/// 每批最多删 `PRUNE_BATCH` 行，删完一批让出执行权再续，避免长时间占住写锁。
///
/// 游标按 rowid 前进：cutoff 列大多没有索引，若每批都从表头重新扫，扫描量会随
/// 过期行数平方增长；按 `rowid > 上一批最大 rowid` 推进，整张表一轮只扫一遍。
async fn prune_table(
    pool: &SqlitePool,
    table: &str,
    column: &str,
    cutoff: i64,
    workers: Option<&crate::workers::Workers>,
) -> Result<u64> {
    // 表名与列名只来自上方常量表，不接受外部输入
    let sql = format!(
        "DELETE FROM {table} WHERE rowid IN \
         (SELECT rowid FROM {table} WHERE rowid > ? AND {column} < ? ORDER BY rowid LIMIT ?) \
         RETURNING rowid"
    );
    let mut total = 0;
    let mut last_rowid: i64 = 0;
    loop {
        let deleted: Vec<i64> = sqlx::query_scalar(&sql)
            .bind(last_rowid)
            .bind(cutoff)
            .bind(PRUNE_BATCH)
            .fetch_all(pool)
            .await?;
        let n = deleted.len() as u64;
        if let Some(workers) = workers {
            workers.progress(crate::workers::Worker::Retention);
        }
        total += n;
        let Some(next) = deleted.into_iter().max() else {
            break;
        };
        last_rowid = next;
        if n < PRUNE_BATCH as u64 {
            break;
        }
        tokio::task::yield_now().await;
    }
    Ok(total)
}

/// 执行一轮清理，返回删除的总行数。
pub async fn prune(pool: &SqlitePool, now: i64) -> Result<u64> {
    prune_all(pool, now, None).await
}

async fn prune_all(
    pool: &SqlitePool,
    now: i64,
    workers: Option<&crate::workers::Workers>,
) -> Result<u64> {
    let mut removed = 0;
    for (table, column, keep_secs) in RULES {
        if *table == "runs" {
            // 云端明细日志保留期按套餐档位（方案 §3.2）：Free 7 天 … Max 90 天；
            // 会员开关关闭时沿用旧的 90 天，不误删存量用户的历史记录。
            removed += prune_runs_by_tier(pool, now, workers).await?;
            continue;
        }
        removed += prune_table(pool, table, column, now - keep_secs, workers).await?;
    }
    // 大量删除后让 SQLite 重新统计索引，查询计划不至于变差
    let _ = sqlx::query("PRAGMA optimize").execute(pool).await;
    Ok(removed)
}

/// 按租户的套餐保留期清理 `runs`（`cloud_retention_days` 来自有效档位）。
/// 批处理仍按 rowid 游标推进，避免长事务占住写锁。
async fn prune_runs_by_tier(
    pool: &SqlitePool,
    now: i64,
    workers: Option<&crate::workers::Workers>,
) -> Result<u64> {
    let enabled = crate::membership::enabled(pool).await.unwrap_or(false);
    let mut total = 0;
    if !enabled {
        // 灰度前 Free 也是 90 天
        return prune_table(pool, "runs", "created_at", now - 90 * DAY, workers).await;
    }
    // 需要清理的最早 cut off：取所有有效档位里最短的那一个，再按租户细分
    let tenants: Vec<i64> = sqlx::query_scalar("SELECT id FROM tenants ORDER BY id")
        .fetch_all(pool)
        .await?;
    for tid in tenants {
        let days = crate::membership::log_retention_days(pool, crate::models::TenantId(tid), now)
            .await
            .unwrap_or(90);
        total += prune_runs_for_tenant(pool, tid, now - days * DAY, workers).await?;
    }
    Ok(total)
}

async fn prune_runs_for_tenant(
    pool: &SqlitePool,
    tenant_id: i64,
    cutoff: i64,
    workers: Option<&crate::workers::Workers>,
) -> Result<u64> {
    let mut total = 0_u64;
    let mut last_rowid: i64 = 0;
    loop {
        let deleted: Vec<i64> = sqlx::query_scalar(
            "DELETE FROM runs WHERE rowid IN \
             (SELECT rowid FROM runs WHERE rowid > ? AND tenant_id = ? AND created_at < ? \
              ORDER BY rowid LIMIT ?) RETURNING rowid",
        )
        .bind(last_rowid)
        .bind(tenant_id)
        .bind(cutoff)
        .bind(PRUNE_BATCH)
        .fetch_all(pool)
        .await?;
        let n = deleted.len() as u64;
        if let Some(workers) = workers {
            workers.progress(crate::workers::Worker::Retention);
        }
        total += n;
        let Some(next) = deleted.into_iter().max() else {
            break;
        };
        last_rowid = next;
        if n < PRUNE_BATCH as u64 {
            break;
        }
        tokio::task::yield_now().await;
    }
    Ok(total)
}

/// 后台循环：启动先跑一轮，之后每 6 小时一次。
pub async fn run_forever(state: Arc<AppState>) {
    let pool = state.pool.clone();
    while !state.workers.stopping() {
        let now = chrono::Utc::now().timestamp();
        let result = prune_all(&pool, now, Some(&state.workers)).await;
        let delay = if result.is_ok() {
            CLEANUP_INTERVAL_SECS
        } else {
            30
        };
        state
            .workers
            .record(crate::workers::Worker::Retention, result.is_ok());
        match result {
            Ok(0) => {}
            Ok(n) => tracing::info!("数据保留清理了 {n} 行过期数据"),
            Err(e) => tracing::warn!("数据保留清理失败: {e:#}"),
        }
        tokio::select! {
            _ = state.workers.shutdown() => break,
            _ = tokio::time::sleep(Duration::from_secs(delay)) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    async fn count(pool: &SqlitePool, table: &str) -> i64 {
        sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn prune_removes_only_rows_past_retention() {
        let dir = tempfile::tempdir().unwrap();
        let pool = db::connect(&dir.path().join("r.db")).await.unwrap();
        let now = 1_800_000_000i64;
        let old = now - 400 * DAY; // 早于所有保留期
        let fresh = now - 3600;
        let fresh_exp = now + 3600;

        sqlx::query(
            "INSERT INTO tenants (id, email, password_hash, created_at) \
             VALUES (1, 'r@example.com', 'x', ?)",
        )
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO devices (id, tenant_id, name, token_hash, created_at) \
             VALUES (1, 1, 'd', 'h', ?)",
        )
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();

        for (label, at, exp, slot) in [("old", old, old, 1i64), ("new", fresh, fresh_exp, 2)] {
            sqlx::query(
                "INSERT INTO runs (id, tenant_id, task_local_id, business_day, outcome, trigger, \
                 created_at) VALUES (?, 1, 't', '2026-01-01', 'done', 'schedule', ?)",
            )
            .bind(format!("run-{label}"))
            .bind(at)
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO cloud_jobs (id, tenant_id, device_id, task_local_id, kind, \
                 business_day, slot, run_at, updated_at, created_at) \
                 VALUES (?, 1, 1, 't', 'site-checkin', '2026-01-01', ?, 0, ?, ?)",
            )
            .bind(format!("job-{label}"))
            .bind(slot)
            .bind(at)
            .bind(at)
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO notifications (id, tenant_id, level, dedup, title, body, next_at, \
                 created_at) VALUES (?, 1, 'alert', ?, 't', 'b', 0, ?)",
            )
            .bind(format!("n-{label}"))
            .bind(format!("d-{label}"))
            .bind(at)
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query("INSERT INTO audit (tenant_id, at, actor, action) VALUES (1, ?, 'a', 'x')")
                .bind(at)
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO claims (tenant_id, site, account, item, day, state, updated_at) \
                 VALUES (1, 's', 'a', 'i', ?, 'done', ?)",
            )
            .bind(format!("day-{label}"))
            .bind(at)
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO commands (id, tenant_id, device_id, task_local_id, created_at) \
                 VALUES (?, 1, 1, 't', ?)",
            )
            .bind(format!("c-{label}"))
            .bind(at)
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO sessions (token_hash, tenant_id, csrf, created_at, expires_at) \
                 VALUES (?, 1, 'c', ?, ?)",
            )
            .bind(format!("s-{label}"))
            .bind(at)
            .bind(exp)
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO email_codes (email, code_hash, expires_at, created_at) \
                 VALUES (?, 'h', ?, ?)",
            )
            .bind(format!("{label}@example.com"))
            .bind(exp)
            .bind(at)
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO pairing_codes (code_hash, tenant_id, expires_at) VALUES (?, 1, ?)",
            )
            .bind(format!("p-{label}"))
            .bind(exp)
            .execute(&pool)
            .await
            .unwrap();
        }

        let removed = prune(&pool, now).await.unwrap();
        assert_eq!(removed, 9, "九张表各删一条过期行");
        for table in [
            "runs",
            "cloud_jobs",
            "notifications",
            "audit",
            "claims",
            "commands",
            "sessions",
            "email_codes",
            "pairing_codes",
        ] {
            assert_eq!(count(&pool, table).await, 1, "{table} 应只保留未过期那条");
        }
    }

    /// 过期行超过一批（PRUNE_BATCH）时游标必须推进到下一批：全部过期行删掉，
    /// 未过期的不能误删（每批只删 rowid 之后的，不会在已删区域里反复扫）。
    #[tokio::test]
    async fn prune_crosses_batches_and_keeps_fresh_rows() {
        let dir = tempfile::tempdir().unwrap();
        let pool = db::connect(&dir.path().join("b.db")).await.unwrap();
        let now = 1_800_000_000i64;
        let old = now - 400 * DAY;
        let fresh = now - 3600;
        sqlx::query(
            "INSERT INTO tenants (id, email, password_hash, created_at) \
             VALUES (1, 'batch@example.com', 'x', ?)",
        )
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();
        let total = PRUNE_BATCH + 5;
        sqlx::query(
            "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM seq WHERE n < ?) \
             INSERT INTO runs (id, tenant_id, task_local_id, business_day, outcome, trigger, created_at) \
             SELECT 'old-' || n, 1, 't', '2026-01-01', 'done', 'schedule', ? FROM seq",
        )
        .bind(total)
        .bind(old)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO runs (id, tenant_id, task_local_id, business_day, outcome, trigger, created_at) \
             VALUES ('fresh', 1, 't', '2026-01-01', 'done', 'schedule', ?)",
        )
        .bind(fresh)
        .execute(&pool)
        .await
        .unwrap();

        let removed = prune(&pool, now).await.unwrap();
        assert_eq!(removed as i64, total, "跨批的过期行应全部删掉");
        assert_eq!(count(&pool, "runs").await, 1);
        let left: String = sqlx::query_scalar("SELECT id FROM runs")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(left, "fresh");
    }
}
