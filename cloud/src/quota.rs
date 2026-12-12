//! 套餐与配额：防止一个租户把整台服务器占满。
//!
//! 三档：invite（邀请制老用户，最宽松）、free（开放注册的默认档）、pro（留给以后）。
//! 配额在写入处检查：快照里的任务数、上传的凭据数、每天新建的云端作业数。

use anyhow::Result;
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
    pool: &SqlitePool,
    tenant: TenantId,
    device_id: i64,
    incoming: i64,
) -> Result<()> {
    let lim = for_tenant(pool, tenant).await?;
    let (others,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM tasks WHERE tenant_id = ? AND device_id != ?")
            .bind(tenant.0)
            .bind(device_id)
            .fetch_one(pool)
            .await?;
    if others + incoming > lim.tasks {
        anyhow::bail!("任务数量超过当前套餐上限（{} 个）", lim.tasks);
    }
    Ok(())
}

/// 今天新建的云端作业还没到上限才允许再建。
pub async fn cloud_runs_available(pool: &SqlitePool, tenant: TenantId) -> Result<bool> {
    let lim = for_tenant(pool, tenant).await?;
    let day_start = chrono::Utc::now()
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .map(|d| d.and_utc().timestamp())
        .unwrap_or(0);
    let (used,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM cloud_jobs WHERE tenant_id = ? AND updated_at >= ?")
            .bind(tenant.0)
            .bind(day_start)
            .fetch_one(pool)
            .await?;
    Ok(used < lim.cloud_runs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_plan_is_the_tightest() {
        assert!(limits("free").tasks < limits("invite").tasks);
        assert!(limits("pro").credentials > limits("free").credentials);
    }
}
