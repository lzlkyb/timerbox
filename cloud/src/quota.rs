//! 套餐与配额：防止一个租户把整台服务器占满。
//!
//! 三档：invite（邀请制老用户，最宽松）、free（开放注册的默认档）、pro（留给以后）。
//! 配额在写入处检查：快照里的任务数、上传的凭据数、每天新建的云端作业数。

use anyhow::Result;
use chrono::{DateTime, NaiveDate, TimeZone};
use chrono_tz::Tz;
use sqlx::SqlitePool;

use crate::models::TenantId;

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// 租户下任务镜像总数
    pub tasks: i64,
    /// 租户下凭据条数
    pub credentials: i64,
    /// 每天新建的云端作业数
    pub cloud_runs: i64,
}

pub fn limits(plan: &str) -> Limits {
    match plan {
        "free" => Limits {
            tasks: 10,
            credentials: 5,
            cloud_runs: 30,
        },
        "pro" => Limits {
            tasks: 50,
            credentials: 20,
            cloud_runs: 300,
        },
        _ => Limits {
            tasks: 100,
            credentials: 50,
            cloud_runs: 500,
        },
    }
}

pub async fn plan_of(pool: &SqlitePool, tenant: TenantId) -> Result<String> {
    let row: Option<(String,)> = sqlx::query_as("SELECT plan FROM tenants WHERE id = ?")
        .bind(tenant.0)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|(p,)| p).unwrap_or_else(|| "free".into()))
}

pub async fn for_tenant(pool: &SqlitePool, tenant: TenantId) -> Result<Limits> {
    Ok(limits(&plan_of(pool, tenant).await?))
}

/// 再加 `adding` 条凭据会不会超。已经存在的主体算覆盖，不占新名额。
pub async fn check_credentials(pool: &SqlitePool, tenant: TenantId, adding: i64) -> Result<()> {
    let lim = for_tenant(pool, tenant).await?;
    let (used,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM credentials WHERE tenant_id = ?")
        .bind(tenant.0)
        .fetch_one(pool)
        .await?;
    if used + adding > lim.credentials {
        anyhow::bail!("凭据数量超过当前套餐上限（{} 条）", lim.credentials);
    }
    Ok(())
}

/// 整份替换某台设备的快照后，租户的任务总数会不会超。
pub async fn check_tasks(
    db: &mut sqlx::SqliteConnection,
    tenant: TenantId,
    device_id: i64,
    incoming: i64,
) -> Result<()> {
    let plan: String = sqlx::query_scalar("SELECT plan FROM tenants WHERE id = ?")
        .bind(tenant.0)
        .fetch_one(&mut *db)
        .await?;
    let lim = limits(&plan);
    let (others,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM tasks WHERE tenant_id = ? AND device_id != ?")
            .bind(tenant.0)
            .bind(device_id)
            .fetch_one(db)
            .await?;
    if others + incoming > lim.tasks {
        anyhow::bail!("任务数量超过当前套餐上限（{} 个）", lim.tasks);
    }
    Ok(())
}

/// 业务日（设备所在时区的当地自然日）的半开时间窗 `[start, end)`，Unix 秒。
///
/// 配额原来按 UTC 日切：中国用户 08:00 重置，0–8 点用一批、8 点后再用一批，
/// 同一业务日最多吃掉双倍配额。这里与 `business_day` 一样按设备时区算。
/// 时区名认不出时退回 `Asia/Shanghai`（与 `executor::today_in` 同一口径）。
pub fn day_window(timezone: &str, now: i64) -> (i64, i64) {
    let tz: Tz = timezone.parse().unwrap_or(chrono_tz::Asia::Shanghai);
    let Some(local) = DateTime::from_timestamp(now, 0).map(|t| t.with_timezone(&tz)) else {
        return (now - 86_400, now + 1);
    };
    let today = local.date_naive();
    let start = local_midnight(today, tz).unwrap_or(now - 86_400);
    let end = today
        .succ_opt()
        .and_then(|next| local_midnight(next, tz))
        .unwrap_or(start + 86_400);
    (start, end)
}

fn local_midnight(day: NaiveDate, tz: Tz) -> Option<i64> {
    tz.from_local_datetime(&day.and_hms_opt(0, 0, 0)?)
        .earliest()
        .map(|dt| dt.timestamp())
}

/// 租户在设备业务日里**新建**的云端作业数。
///
/// 只数 `created_at` 落在这个业务日内的作业：原来按 `updated_at` 计数，
/// 跨天被重试的旧作业会被算进新一天的名额。
pub async fn cloud_runs_used(
    pool: &SqlitePool,
    tenant: TenantId,
    timezone: &str,
    now: i64,
) -> Result<i64> {
    let (day_start, day_end) = day_window(timezone, now);
    let (used,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM cloud_jobs \
         WHERE tenant_id = ? AND created_at >= ? AND created_at < ? AND trigger <> 'handoff'",
    )
    .bind(tenant.0)
    .bind(day_start)
    .bind(day_end)
    .fetch_one(pool)
    .await?;
    Ok(used)
}

/// 今天新建的云端作业还没到上限才允许再建。`timezone` 见 [`day_window`]。
pub async fn cloud_runs_available(
    pool: &SqlitePool,
    tenant: TenantId,
    timezone: &str,
    now: i64,
) -> Result<bool> {
    let lim = for_tenant(pool, tenant).await?;
    Ok(cloud_runs_used(pool, tenant, timezone, now).await? < lim.cloud_runs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn free_plan_is_the_tightest() {
        assert!(limits("free").tasks < limits("invite").tasks);
        assert!(limits("pro").credentials > limits("free").credentials);
    }

    #[test]
    fn quota_day_follows_device_timezone() {
        // 2026-12-14 16:30 UTC = 北京 2026-12-15 00:30
        let now = Utc
            .with_ymd_and_hms(2026, 12, 14, 16, 30, 0)
            .unwrap()
            .timestamp();
        let beijing_start = Utc
            .with_ymd_and_hms(2026, 12, 14, 16, 0, 0)
            .unwrap()
            .timestamp();
        let (start, end) = day_window("Asia/Shanghai", now);
        assert_eq!(start, beijing_start, "北京的业务日应从当地零点开始");
        assert_eq!(end, beijing_start + 86_400);

        // 同一时刻纽约还是 12 月 14 日中午（EST = UTC-5）
        let (ny_start, _) = day_window("America/New_York", now);
        assert_eq!(
            ny_start,
            Utc.with_ymd_and_hms(2026, 12, 14, 5, 0, 0)
                .unwrap()
                .timestamp()
        );

        // 认不出的时区名按北京口径兜底，与 executor::today_in 一致
        assert_eq!(day_window("Not/AZone", now).0, beijing_start);
    }
}
