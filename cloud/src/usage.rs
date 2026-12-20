//! 统一租户计量时区与每日执行额度预留（方案 §4.2）。
//!
//! - 计量时区保存在 `settings`（`usage_timezone`，默认 `Asia/Shanghai`），与各任务自己的
//!   调度时区无关：任务仍按各自时区排期，额度统一按租户计量时区结算；
//! - 当前计量窗口（`usage_window_start/end/timezone`）在窗口开始时固定并落库：
//!   中途修改计量时区只影响下一个窗口，当前窗口内已经使用的额度不会被重置；
//! - 额度预留与作业创建在同一事务里写 `cloud_usage_reservations`（唯一约束
//!   `(tenant_id, job_id)` 防重复预留）；释放用 `released_at = COALESCE(released_at, ?)`
//!   保证同一作业只释放一次，释放后的作业不再计入额度；
//! - 重试复用同一个作业行，不会新建预留，因此不重复占用额度。

use anyhow::Result;
use sqlx::{SqliteConnection, SqlitePool};

use crate::models::TenantId;
use crate::quota;

/// 租户统一计量时区（IANA 名）。
pub const TIMEZONE_KEY: &str = "usage_timezone";
/// 当前固定窗口的起止与所用时区，由服务端维护，见模块注释。
pub const WINDOW_START_KEY: &str = "usage_window_start";
pub const WINDOW_END_KEY: &str = "usage_window_end";
pub const WINDOW_ZONE_KEY: &str = "usage_window_timezone";
pub const DEFAULT_TIMEZONE: &str = "Asia/Shanghai";

/// 一个计量窗口：`[start, end)` 半开区间，按 `timezone` 的当地自然日切分。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    pub timezone: String,
    pub start: i64,
    pub end: i64,
}

/// 时区名必须是能解析的 IANA 名，避免写错后所有人额度窗口错乱。
pub fn valid_timezone(tz: &str) -> bool {
    tz.parse::<chrono_tz::Tz>().is_ok()
}

async fn setting(conn: &mut SqliteConnection, key: &str) -> Result<Option<String>> {
    let row: Option<(String,)> = sqlx::query_as("SELECT value FROM settings WHERE key = ?")
        .bind(key)
        .fetch_optional(&mut *conn)
        .await?;
    Ok(row.map(|(v,)| v))
}

async fn put_setting(conn: &mut SqliteConnection, key: &str, value: &str) -> Result<()> {
    sqlx::query(
        "INSERT INTO settings (key, value) VALUES (?, ?) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// 当前配置的计量时区（未配置或写错时按 `Asia/Shanghai`）。
pub async fn timezone_in(conn: &mut SqliteConnection) -> Result<String> {
    Ok(match setting(conn, TIMEZONE_KEY).await? {
        Some(tz) if valid_timezone(tz.trim()) => tz.trim().to_string(),
        _ => DEFAULT_TIMEZONE.to_string(),
    })
}

pub async fn timezone(pool: &SqlitePool) -> Result<String> {
    let mut conn = pool.acquire().await?;
    timezone_in(&mut conn).await
}

/// 当前计量窗口。缓存窗口仍覆盖 `now` 时直接沿用（时区变更不重置已用额度）；
/// 否则用当前时区算出新窗口并落库。
pub async fn window_in(conn: &mut SqliteConnection, now: i64) -> Result<Window> {
    let cached_start: Option<i64> = setting(conn, WINDOW_START_KEY)
        .await?
        .and_then(|v| v.trim().parse().ok());
    let cached_end: Option<i64> = setting(conn, WINDOW_END_KEY)
        .await?
        .and_then(|v| v.trim().parse().ok());
    if let (Some(start), Some(end)) = (cached_start, cached_end)
        && start <= now
        && now < end
    {
        let zone = setting(conn, WINDOW_ZONE_KEY)
            .await?
            .filter(|z| valid_timezone(z.trim()))
            .map(|z| z.trim().to_string())
            .unwrap_or_else(|| DEFAULT_TIMEZONE.to_string());
        return Ok(Window {
            timezone: zone,
            start,
            end,
        });
    }
    let timezone = timezone_in(conn).await?;
    let (start, end) = quota::day_window(&timezone, now);
    put_setting(conn, WINDOW_START_KEY, &start.to_string()).await?;
    put_setting(conn, WINDOW_END_KEY, &end.to_string()).await?;
    put_setting(conn, WINDOW_ZONE_KEY, &timezone).await?;
    Ok(Window {
        timezone,
        start,
        end,
    })
}

pub async fn window(pool: &SqlitePool, now: i64) -> Result<Window> {
    let mut conn = pool.acquire().await?;
    window_in(&mut conn, now).await
}

/// 窗口内已占用的云端执行次数：`created_at` 落在窗口内、非 `handoff` 的作业，
/// 且没有被释放过预留（释放后不再计入）。没有预留行的历史作业照常计入，保持旧数据口径。
pub async fn used_in(conn: &mut SqliteConnection, tenant: TenantId, win: &Window) -> Result<i64> {
    let (used,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM cloud_jobs j \
         WHERE j.tenant_id = ? AND j.created_at >= ? AND j.created_at < ? AND j.trigger <> 'handoff' \
           AND NOT EXISTS (SELECT 1 FROM cloud_usage_reservations r \
                           WHERE r.tenant_id = j.tenant_id AND r.job_id = j.id AND r.released_at IS NOT NULL)",
    )
    .bind(tenant.0)
    .bind(win.start)
    .bind(win.end)
    .fetch_one(&mut *conn)
    .await?;
    Ok(used)
}

/// 某个租户在当前计量窗口内已占用的次数。
pub async fn used(pool: &SqlitePool, tenant: TenantId, now: i64) -> Result<i64> {
    let win = window(pool, now).await?;
    let mut conn = pool.acquire().await?;
    used_in(&mut conn, tenant, &win).await
}

/// 为新建作业预留一次额度。与作业插入在同一事务里调用；
/// 唯一约束 `(tenant_id, job_id)` 保证同一作业重复调用只记一次。
pub async fn reserve(
    conn: &mut SqliteConnection,
    tenant: TenantId,
    job_id: &str,
    win: &Window,
    now: i64,
) -> Result<bool> {
    let inserted = sqlx::query(
        "INSERT OR IGNORE INTO cloud_usage_reservations \
         (tenant_id, job_id, day_start, day_end, reserved_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(tenant.0)
    .bind(job_id)
    .bind(win.start)
    .bind(win.end)
    .bind(now)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    Ok(inserted == 1)
}

/// 幂等释放一次预留（作业未开始执行且不会执行时调用）。返回是否命中已有预留。
pub async fn release(
    conn: &mut SqliteConnection,
    tenant: TenantId,
    job_id: &str,
    now: i64,
) -> Result<bool> {
    let changed = sqlx::query(
        "UPDATE cloud_usage_reservations SET released_at = COALESCE(released_at, ?) \
         WHERE tenant_id = ? AND job_id = ?",
    )
    .bind(now)
    .bind(tenant.0)
    .bind(job_id)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    Ok(changed > 0)
}

/// 独立连接上释放一次预留（作业未开始即被跳过时调用）。幂等。
pub async fn release_now(pool: &SqlitePool, tenant: TenantId, job_id: &str) -> Result<bool> {
    let now = chrono::Utc::now().timestamp();
    let mut conn = pool.acquire().await?;
    release(&mut conn, tenant, job_id, now).await
}

/// 排队作业开始前重新核对会员资格（方案 §4.2）：会员到期导致额度下降后，
/// 当前计量窗口内按创建顺序超出新额度的 `queued` 作业不再启动，并幂等释放其预留。
/// 已经开始的作业不在此列（允许安全完成）。仅在会员开关打开时生效。
pub(crate) async fn trim_queue_to_limit(conn: &mut SqliteConnection, now: i64) -> Result<usize> {
    if !crate::membership::enabled_in(conn).await? {
        return Ok(0);
    }
    let win = window_in(conn, now).await?;
    // 每个租户在窗口内可执行的作业数上限由各自的有效档位决定
    let tenants: Vec<(i64,)> =
        sqlx::query_as("SELECT DISTINCT tenant_id FROM cloud_jobs WHERE status = 'queued'")
            .fetch_all(&mut *conn)
            .await?;
    let mut trimmed = 0;
    for (tenant_id,) in tenants {
        let tenant = TenantId(tenant_id);
        let limit = crate::quota::effective_limits_in(conn, tenant, now)
            .await?
            .cloud_runs;
        // 已经在窗口里开始的作业（running / 终态）照常完成并占用名额，不能给它们退款；
        // 被本流程收掉的作业（预留已释放）不算已开始，否则会连带把后面的排队作业也收掉。
        // 余下的名额才留给排队作业，按创建顺序先到先得（方案 §4.2）。
        let (started,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM cloud_jobs j \
             WHERE j.tenant_id = ? AND j.created_at >= ? AND j.created_at < ? AND j.trigger <> 'handoff' \
               AND j.status <> 'queued' \
               AND NOT EXISTS (SELECT 1 FROM cloud_usage_reservations r \
                               WHERE r.tenant_id = j.tenant_id AND r.job_id = j.id AND r.released_at IS NOT NULL)",
        )
        .bind(tenant_id)
        .bind(win.start)
        .bind(win.end)
        .fetch_one(&mut *conn)
        .await?;
        let queued_allowance = (limit - started).max(0);
        let keep: Vec<(String,)> = sqlx::query_as(
            "SELECT j.id FROM cloud_jobs j \
             WHERE j.tenant_id = ? AND status = 'queued' \
               AND j.created_at >= ? AND j.created_at < ? AND j.trigger <> 'handoff' \
             ORDER BY j.created_at ASC, j.rowid ASC LIMIT ?",
        )
        .bind(tenant_id)
        .bind(win.start)
        .bind(win.end)
        .bind(queued_allowance)
        .fetch_all(&mut *conn)
        .await?;
        let keep: std::collections::HashSet<String> = keep.into_iter().map(|(id,)| id).collect();
        let queued: Vec<(String,)> = sqlx::query_as(
            "SELECT id FROM cloud_jobs WHERE tenant_id = ? AND status = 'queued' \
               AND created_at >= ? AND created_at < ? AND trigger <> 'handoff'",
        )
        .bind(tenant_id)
        .bind(win.start)
        .bind(win.end)
        .fetch_all(&mut *conn)
        .await?;
        for (job_id,) in queued {
            if keep.contains(&job_id) {
                continue;
            }
            let changed = sqlx::query(
                "UPDATE cloud_jobs SET status = 'failed', \
                 detail = '会员到期后额度下降，排队已超出当前套餐额度，本次未启动', updated_at = ? \
                 WHERE id = ? AND status = 'queued'",
            )
            .bind(now)
            .bind(&job_id)
            .execute(&mut *conn)
            .await?
            .rows_affected();
            if changed == 1 {
                release(conn, tenant, &job_id, now).await?;
                trimmed += 1;
            }
        }
    }
    Ok(trimmed)
}

/// 因会员到期降级（`membership_downgrade`）而暂停的任务：其尚未开始的排队作业
/// 不启动并幂等释放预留（方案 §4.2「排队作业真正开始前重新检查会员资格」）。
pub async fn trim_paused_tasks(
    conn: &mut SqliteConnection,
    tenant: TenantId,
    now: i64,
) -> Result<usize> {
    let job_ids: Vec<(String,)> = sqlx::query_as(
        "SELECT j.id FROM cloud_jobs j JOIN tasks t \
           ON t.tenant_id = j.tenant_id AND t.device_id = j.device_id AND t.local_id = j.task_local_id \
         WHERE j.tenant_id = ? AND j.status = 'queued' AND t.paused = 1",
    )
    .bind(tenant.0)
    .fetch_all(&mut *conn)
    .await?;
    let mut trimmed = 0;
    for (job_id,) in job_ids {
        let changed = sqlx::query(
            "UPDATE cloud_jobs SET status = 'failed', \
             detail = '会员到期后任务已暂停，排队作业未启动', updated_at = ? \
             WHERE id = ? AND status = 'queued'",
        )
        .bind(now)
        .bind(&job_id)
        .execute(&mut *conn)
        .await?
        .rows_affected();
        if changed == 1 {
            release(conn, tenant, &job_id, now).await?;
            trimmed += 1;
        }
    }
    Ok(trimmed)
}

/// 独立事务里执行一次「排队作业重核会员资格」（`claim_due` 在同一事务内调用 `trim_queue_to_limit`）。
/// 返回本次收掉（置失败并释放预留）的排队作业数。
pub async fn trim_queue(pool: &SqlitePool, now: i64) -> Result<usize> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let n = trim_queue_to_limit(&mut tx, now).await?;
    tx.commit().await?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timezone_validation_accepts_iana_names_only() {
        assert!(valid_timezone("Asia/Shanghai"));
        assert!(valid_timezone("America/New_York"));
        assert!(!valid_timezone("Beijing"));
        assert!(!valid_timezone(""));
    }
}
