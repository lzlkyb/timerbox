//! 权益计算观察模式（方案 §11 第一阶段）。
//!
//! `membership_enabled` 关闭期间，配额计算仍按旧口径（Free 10 任务 / 5 凭据）执行，
//! 同时把「打开开关后将会生效的新额度」与旧额度的差异按天写入只追加表
//! `membership_shadow_diffs`，不影响任何实际行为。灰度打开前可据此回答：
//! 有多少租户会被收紧、收紧哪些配额项。
//!
//! 表内只含租户 id、配额项名称与额度数字，不包含任何凭据内容。

use anyhow::Result;
use serde_json::{Value, json};
use sqlx::{SqliteConnection, SqlitePool};

use crate::models::TenantId;
use crate::quota::Limits;

/// 比较新旧额度并记录差异（同一租户同一天同一配额项只留一条，`INSERT OR IGNORE`）。
/// 调用方通常忽略返回错误：观察模式失败绝不能影响实际配额检查。
pub async fn record_diffs(
    conn: &mut SqliteConnection,
    tenant: TenantId,
    day: &str,
    now: i64,
    old: &Limits,
    new: &Limits,
) -> Result<()> {
    let items: [(&str, i64, i64); 8] = [
        ("cloud_tasks", old.tasks, new.tasks),
        ("cloud_accounts", old.credentials, new.credentials),
        ("daily_cloud_runs", old.cloud_runs, new.cloud_runs),
        ("devices", old.devices, new.devices),
        (
            "log_retention_days",
            old.log_retention_days,
            new.log_retention_days,
        ),
        ("webhook", i64::from(old.webhook), i64::from(new.webhook)),
        (
            "batch_create",
            i64::from(old.batch_create),
            i64::from(new.batch_create),
        ),
        ("ai_daily_limit", old.ai_daily_limit, new.ai_daily_limit),
    ];
    // 只有差异项才写库；合成一条多行 INSERT，热路径上每次调用最多一次写往返
    let rows: Vec<(&str, i64, i64)> = items
        .into_iter()
        .filter(|(_, old_limit, new_limit)| old_limit != new_limit)
        .collect();
    if rows.is_empty() {
        return Ok(());
    }
    let placeholders = vec!["(?, ?, ?, ?, ?, ?)"; rows.len()].join(", ");
    let sql = format!(
        "INSERT OR IGNORE INTO membership_shadow_diffs \
         (day, scope, tenant_id, old_limit, new_limit, seen_at) VALUES {placeholders}"
    );
    let mut query = sqlx::query(&sql);
    for (scope, old_limit, new_limit) in &rows {
        query = query
            .bind(day)
            .bind(*scope)
            .bind(tenant.0)
            .bind(*old_limit)
            .bind(*new_limit)
            .bind(now);
    }
    query.execute(&mut *conn).await?;
    Ok(())
}

/// 管理端只读汇总（`GET /api/app/admin/membership/shadow-diffs`）：
/// 按天与配额项列出受影响租户数（收紧 / 放宽分开计数）。
pub async fn admin_summary(pool: &SqlitePool, days: i64, now: i64) -> Result<Value> {
    let days = days.clamp(1, 90);
    let today = crate::bjtime::today();
    let from_day = (today - chrono::Days::new((days - 1) as u64))
        .format("%Y-%m-%d")
        .to_string();
    let rows: Vec<(String, String, i64, i64, i64, i64)> = sqlx::query_as(
        "SELECT day, scope, old_limit, new_limit, COUNT(*) AS tenants, \
                SUM(CASE WHEN old_limit > new_limit THEN 1 ELSE 0 END) AS tightened \
         FROM membership_shadow_diffs WHERE day >= ? \
         GROUP BY day, scope, old_limit, new_limit \
         ORDER BY day DESC, scope ASC, old_limit ASC",
    )
    .bind(&from_day)
    .fetch_all(pool)
    .await?;
    let diffs: Vec<Value> = rows
        .into_iter()
        .map(|(day, scope, old_limit, new_limit, tenants, tightened)| {
            json!({
                "day": day,
                "scope": scope,
                "old_limit": old_limit,
                "new_limit": new_limit,
                "tenants": tenants,
                "tightened": tightened,
                "loosened": tenants - tightened,
            })
        })
        .collect();
    let (total_tenants, tighten_tenants, records): (i64, i64, i64) = sqlx::query_as(
        "SELECT COUNT(DISTINCT tenant_id), \
                COUNT(DISTINCT CASE WHEN old_limit > new_limit THEN tenant_id END), \
                COUNT(*) \
         FROM membership_shadow_diffs WHERE day >= ?",
    )
    .bind(&from_day)
    .fetch_one(pool)
    .await?;
    let enabled = crate::membership::enabled(pool).await.unwrap_or(false);
    let _ = now;
    Ok(json!({
        "enabled": enabled,
        "window_days": days,
        "from_day": from_day,
        "summary": {
            "tenants": total_tenants,
            "tighten_tenants": tighten_tenants,
            "records": records,
        },
        "diffs": diffs,
    }))
}
