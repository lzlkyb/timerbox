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
    ("install_receipts", "expires_at", 0),
    ("email_codes", "expires_at", 0),
    ("pairing_codes", "expires_at", 0),
    // 会员相关只追加表：观察差异、对账日切、支付流水与待认领流水按长窗口清理，
    // 避免长期运行后无限增长。payment_events 是查账去重依据，保留期需大于账单可回溯期。
    ("membership_shadow_diffs", "seen_at", 180 * DAY),
    ("billing_daily_closes", "created_at", 400 * DAY),
    ("billing_unmatched_transactions", "created_at", 400 * DAY),
    ("payment_events", "created_at", 400 * DAY),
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
    // 清理前 3 天提醒：明细日志按档位保留期到期前通知用户（方案 §5.3）
    const PRUNE_NOTICE_DAYS: i64 = 3;
    let tenants: Vec<i64> = sqlx::query_scalar("SELECT id FROM tenants ORDER BY id")
        .fetch_all(pool)
        .await?;
    // 一次取全部租户的有效档位，避免逐租户重复查 subscriptions / settings
    let tiers = crate::membership_report::tenant_tiers(pool, now).await?;
    for tid in tenants {
        let tier = tiers
            .get(&tid)
            .map(|(tier, _)| *tier)
            .unwrap_or(crate::membership::Tier::Free);
        let days = crate::membership::limits_for(tier, true)
            .log_retention_days
            .max(1);
        let cutoff = now - days * DAY;
        if let Err(e) =
            notice_expiring_runs(pool, tid, tier, now, days, cutoff, PRUNE_NOTICE_DAYS).await
        {
            tracing::warn!("写入运行明细清理提醒失败 tid={tid}: {e:#}");
        }
        total += prune_runs_for_tenant(pool, tid, cutoff, workers).await?;
    }
    Ok(total)
}

/// 清理前 3 天提醒（方案 §5.3）：对即将在 3 天内按档位保留期清理的运行明细写站内通知。
/// 通知按 `(tenant, 期限日所在周)` 去重，同一租户每周最多一条；清理任务每 6 小时跑一次也不会刷屏。
#[allow(clippy::too_many_arguments)]
async fn notice_expiring_runs(
    pool: &SqlitePool,
    tenant_id: i64,
    tier: crate::membership::Tier,
    now: i64,
    days: i64,
    cutoff: i64,
    notice_days: i64,
) -> Result<()> {
    // 即将在 3 天内到期清理的记录：到期时间 = created_at + days*DAY，落在 [now, now + 3 天)
    let soon = cutoff + notice_days * DAY;
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM runs WHERE tenant_id = ? AND created_at >= ? AND created_at < ?",
    )
    .bind(tenant_id)
    .bind(cutoff)
    .bind(soon)
    .fetch_one(pool)
    .await?;
    if n == 0 {
        return Ok(());
    }
    let bucket = cutoff.div_euclid(DAY).div_euclid(7);
    let title = format!("{n} 条运行明细将在 {notice_days} 天内到期清理");
    let body = format!(
        "你当前是 {}（{}），明细日志保留 {days} 天。现有 {n} 条运行记录将在 {notice_days} 天内陆续达到保留期并被清理。\
         如需留存，请在桌面端「执行日志」导出 CSV / JSON；升级会员可延长保留期。清理只影响明细日志，不影响任务与账号配置。",
        tier.display_name(),
        tier.subtitle()
    );
    let _ = crate::notices::create(
        pool,
        tenant_id,
        "retention",
        &format!("retention:runs:{tenant_id}:{bucket}"),
        &title,
        &body,
        now,
    )
    .await;
    Ok(())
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

    #[tokio::test]
    async fn prune_notifies_once_before_runs_expire() {
        let dir = tempfile::tempdir().unwrap();
        let pool = db::connect(&dir.path().join("notice.db")).await.unwrap();
        let now = chrono::Utc::now().timestamp();
        crate::settings::set(&pool, crate::membership::ENABLED, "1")
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO tenants (id, email, password_hash, plan, created_at) \
             VALUES (1, 'retention@example.com', 'x', 'free', ?)",
        )
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();
        // Plus 档：明细日志保留 30 天
        sqlx::query(
            "INSERT INTO subscriptions (tenant_id, tier, status, source, source_ref, starts_at, ends_at, created_at) \
             VALUES (1, 'plus', 'active', 'grant', 'g1', ?, ?, ?)",
        )
        .bind(now - 100)
        .bind(now + 20 * DAY)
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();
        for (id, at) in [
            ("old", now - 31 * DAY),
            ("expiring-1", now - 29 * DAY),
            ("expiring-2", now - 28 * DAY),
            ("fresh", now - 3600),
        ] {
            sqlx::query(
                "INSERT INTO runs (id, tenant_id, task_local_id, business_day, outcome, trigger, created_at) \
                 VALUES (?, 1, 't', '2026-01-01', 'done', 'schedule', ?)",
            )
            .bind(id)
            .bind(at)
            .execute(&pool)
            .await
            .unwrap();
        }
        assert!(crate::membership::enabled(&pool).await.unwrap());
        let tier = crate::membership::effective_tier(&pool, crate::models::TenantId(1), now)
            .await
            .unwrap();
        assert_eq!(tier, crate::membership::Tier::Plus);
        let days = crate::membership::log_retention_days(&pool, crate::models::TenantId(1), now)
            .await
            .unwrap();
        assert_eq!(days, 30, "Plus 档明细日志保留 30 天");
        let before: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM user_notices WHERE tenant_id = 1")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(before, 0);

        prune(&pool, now).await.unwrap();
        // 同一天/同一周重跑：不重复通知
        prune(&pool, now + 3600).await.unwrap();
        let notices: Vec<(String, String, String)> =
            sqlx::query_as("SELECT kind, title, body FROM user_notices WHERE tenant_id = 1")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(notices.len(), 1, "清理前提醒同租户同周只发一次");
        assert_eq!(notices[0].0, "retention");
        assert!(notices[0].1.contains("2 条运行明细"), "{}", notices[0].1);
        assert!(notices[0].1.contains("3 天内"), "{}", notices[0].1);
        assert!(notices[0].2.contains("保留 30 天"), "{}", notices[0].2);
        assert!(notices[0].2.contains("执行日志"), "{}", notices[0].2);
        assert!(notices[0].2.contains("CSV / JSON"), "{}", notices[0].2);
        // 过期的 old 被清掉；窗口内与未到期记录保留
        let left: Vec<String> = sqlx::query_scalar("SELECT id FROM runs ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(left, vec!["expiring-1", "expiring-2", "fresh"]);
    }
}
