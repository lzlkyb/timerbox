//! 套餐与配额：防止一个租户把整台服务器占满。
//!
//! 有效额度来自 `membership::effective_limits_in`（管理员身份 + 有效订阅 + 会员开关）。
//! `limits(plan)` 只是按套餐编码查表（供不拿数据库的调用点用），未知套餐按 Free，不授予高额度。
//!
//! 配额在写入处检查：快照里的任务数、上传的凭据数、每天新建的云端作业数。

use chrono::{DateTime, NaiveDate, TimeZone};
use chrono_tz::Tz;
use sqlx::{SqliteConnection, SqlitePool};

use anyhow::Result;

use crate::membership::{self, Tier};
use crate::models::TenantId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// 租户下任务镜像总数
    pub tasks: i64,
    /// 租户下凭据条数
    pub credentials: i64,
    /// 每天新建的云端作业数
    pub cloud_runs: i64,
    /// 绑定设备数（后续批次接入拦截）
    pub devices: i64,
    /// 明细日志保留天数
    pub log_retention_days: i64,
    /// 是否允许 Webhook 通知渠道
    pub webhook: bool,
    /// 是否允许多账号批量创建与错峰
    pub batch_create: bool,
    /// 官方云端 AI 每天可转发多少次请求；0 = 不按档位，沿用全局 `TIMERBOX_AI_DAILY_LIMIT`
    pub ai_daily_limit: i64,
    /// 人工支持时效（小时），已废弃不再承诺；保留字段仅供旧客户端兼容，始终为 0
    pub support_hours: i64,
}

/// 按套餐编码查额度。未知套餐或缺失按 Free；兼容 `invite` 旧值（迁移前）。
pub fn limits(plan: &str) -> Limits {
    let tier = match plan {
        "invite" => Tier::LegacyInvite,
        _ => Tier::from_plan(plan).unwrap_or(Tier::Free),
    };
    tier.limits()
}

/// 租户 `tenants.plan` 字段（不做有效订阅计算）。
pub async fn plan_of(pool: &SqlitePool, tenant: TenantId) -> Result<String> {
    let row: Option<(String,)> = sqlx::query_as("SELECT plan FROM tenants WHERE id = ?")
        .bind(tenant.0)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|(p,)| p).unwrap_or_else(|| "free".into()))
}

/// 租户的有效额度：管理员身份 + 有效订阅 + 会员开关。
pub async fn for_tenant(pool: &SqlitePool, tenant: TenantId) -> Result<Limits> {
    let mut conn = pool.acquire().await?;
    effective_limits_in(&mut conn, tenant, chrono::Utc::now().timestamp()).await
}

/// 在已有连接 / 事务里算有效额度（避免检查时另开连接看不到事务里的写入）。
pub async fn effective_limits_in(
    conn: &mut SqliteConnection,
    tenant: TenantId,
    now: i64,
) -> Result<Limits> {
    membership::effective_limits_in(conn, tenant, now).await
}

/// 配额不足的结构化错误（方案 §8）：`code` 稳定、`error` 可读，附带当前用量、
/// 上限与建议升级到的档位。旧客户端只读 `error` 字段，不受影响。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaExceeded {
    pub code: &'static str,
    pub error: String,
    pub used: i64,
    pub limit: i64,
    pub required_tier: &'static str,
}

impl QuotaExceeded {
    /// 写进 JSON 响应的形状：`{"code","error","used","limit","required_tier"}`。
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "code": self.code,
            "error": self.error,
            "used": self.used,
            "limit": self.limit,
            "required_tier": self.required_tier,
        })
    }
}

impl std::fmt::Display for QuotaExceeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.error)
    }
}

impl std::error::Error for QuotaExceeded {}

/// 当前档位之上、能解决这次超限的最近付费档。
pub(crate) fn next_paid_tier(tier: Tier) -> &'static str {
    match tier {
        Tier::Free => "starter",
        Tier::Starter => "plus",
        Tier::Plus => "pro",
        Tier::Pro | Tier::Max | Tier::LegacyPro | Tier::LegacyInvite => "max",
    }
}

fn quota_failure(code: &'static str, error: String) -> QuotaExceeded {
    QuotaExceeded {
        code,
        error,
        used: 0,
        limit: 0,
        required_tier: "starter",
    }
}

/// 再加 `adding` 条凭据会不会超。已经存在的主体算覆盖，不占新名额。
pub async fn check_credentials(
    pool: &SqlitePool,
    tenant: TenantId,
    adding: i64,
) -> std::result::Result<(), QuotaExceeded> {
    let now = chrono::Utc::now().timestamp();
    let lim = async {
        let mut db = pool.acquire().await?;
        membership::limits_in(&mut db, tenant, now, true).await
    }
    .await
    .map_err(|e| quota_failure("quota_check_failed", format!("读取套餐额度失败：{e}")))?;
    let (used,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM credentials WHERE tenant_id = ?")
        .bind(tenant.0)
        .fetch_one(pool)
        .await
        .map_err(|e| quota_failure("quota_check_failed", format!("读取凭据用量失败：{e}")))?;
    if used + adding > lim.credentials {
        let tier = membership::effective_tier(pool, tenant, now)
            .await
            .unwrap_or(Tier::Free);
        return Err(QuotaExceeded {
            code: "cloud_account_limit_reached",
            error: format!(
                "云端账号（凭据）已达当前套餐上限（{} 条），可删除不用的凭据或升级会员",
                lim.credentials
            ),
            used,
            limit: lim.credentials,
            required_tier: next_paid_tier(tier),
        });
    }
    Ok(())
}

/// 整份替换某台设备的快照后，只计算各设备的云端任务，忽略本地镜像。
pub async fn check_tasks(
    db: &mut SqliteConnection,
    tenant: TenantId,
    device_id: i64,
    incoming: i64,
) -> std::result::Result<(), QuotaExceeded> {
    let now = chrono::Utc::now().timestamp();
    let lim = membership::limits_in(db, tenant, now, true)
        .await
        .map_err(|e| quota_failure("quota_check_failed", format!("读取套餐额度失败：{e}")))?;
    let (others,): (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM tasks WHERE tenant_id = ? AND executor = 'cloud' AND device_id IS NOT ?")
            .bind(tenant.0)
            .bind(device_id)
            .fetch_one(&mut *db)
            .await
            .map_err(|e| quota_failure("quota_check_failed", format!("读取任务用量失败：{e}")))?;
    if others + incoming > lim.tasks {
        // 已超限（如会员到期降级后）时允许提交「不增加现有任务数」的快照：
        // 桌面端要能继续同步启用/停用、改名、保留项等变更，超出的云端任务由
        // 降级逻辑（`membership_downgrade`）暂停；只有想让任务数继续超过上限时才拒绝。
        let (existing,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM tasks WHERE tenant_id = ? AND executor = 'cloud'")
                .bind(tenant.0)
                .fetch_one(&mut *db)
                .await
                .map_err(|e| {
                    quota_failure("quota_check_failed", format!("读取任务用量失败：{e}"))
                })?;
        if others + incoming <= existing {
            return Ok(());
        }
        let tier = membership::effective_tier_in(db, tenant, now)
            .await
            .unwrap_or(Tier::Free);
        return Err(QuotaExceeded {
            code: "cloud_task_limit_reached",
            error: format!(
                "云端任务已达当前套餐上限（{} 个），可切换回本地、删除任务或升级会员",
                lim.tasks
            ),
            used: others + incoming,
            limit: lim.tasks,
            required_tier: next_paid_tier(tier),
        });
    }
    Ok(())
}

/// 新登记一台设备会不会超过套餐设备数上限（方案 §3.2 / §3.9）。
/// 已吊销的设备释放名额；登录开关由调用方判定（只对 `membership_enabled` 打开时生效）。
pub async fn check_devices(
    pool: &SqlitePool,
    tenant: TenantId,
    adding: i64,
) -> std::result::Result<(), QuotaExceeded> {
    // 会员开关关闭（灰度前）不限制设备数，保持存量行为；开关打开后按有效档位拦截
    if !membership::enabled(pool).await.unwrap_or(false) {
        return Ok(());
    }
    let now = chrono::Utc::now().timestamp();
    let lim = for_tenant(pool, tenant)
        .await
        .map_err(|e| quota_failure("quota_check_failed", format!("读取套餐额度失败：{e}")))?;
    let (used,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM devices WHERE tenant_id = ?")
        .bind(tenant.0)
        .fetch_one(pool)
        .await
        .map_err(|e| quota_failure("quota_check_failed", format!("读取设备用量失败：{e}")))?;
    if used + adding > lim.devices {
        let tier = membership::effective_tier(pool, tenant, now)
            .await
            .unwrap_or(Tier::Free);
        return Err(QuotaExceeded {
            code: "cloud_device_limit_reached",
            error: format!(
                "绑定设备已达当前套餐上限（{} 台），可移除不用的设备或升级会员",
                lim.devices
            ),
            used,
            limit: lim.devices,
            required_tier: next_paid_tier(tier),
        });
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

/// 租户当前计量窗口里**新建**的云端作业数（方案 §4.2 统一计量时区，见 [`crate::usage`]）。
///
/// 只数 `created_at` 落在当前窗口内、非 `handoff` 且未被释放预留的作业：
/// 原来按 `updated_at` 计数，跨天被重试的旧作业会被算进新一天的名额。
pub async fn cloud_runs_used(pool: &SqlitePool, tenant: TenantId, now: i64) -> Result<i64> {
    crate::usage::used(pool, tenant, now).await
}

/// 事务内读取当前计量窗口并统计已用额度（窗口固定在事务连接里算，改时区不重置）。
pub async fn usage_window_in(db: &mut SqliteConnection, now: i64) -> Result<crate::usage::Window> {
    crate::usage::window_in(db, now).await
}

/// 事务内统计某计量窗口已用额度。
pub async fn usage_used_in(
    db: &mut SqliteConnection,
    tenant: TenantId,
    win: &crate::usage::Window,
) -> Result<i64> {
    crate::usage::used_in(db, tenant, win).await
}

/// 事务内为新建作业预留一次额度（与作业插入同事务，唯一约束防重复）。
pub async fn usage_reserve(
    db: &mut SqliteConnection,
    tenant: TenantId,
    job_id: &str,
    win: &crate::usage::Window,
    now: i64,
) -> Result<bool> {
    crate::usage::reserve(db, tenant, job_id, win, now).await
}

/// 事务内幂等释放一次预留。
pub async fn usage_release(
    db: &mut SqliteConnection,
    tenant: TenantId,
    job_id: &str,
    now: i64,
) -> Result<bool> {
    crate::usage::release(db, tenant, job_id, now).await
}

/// 当前计量窗口还没到上限才允许再建。
pub async fn cloud_runs_available(pool: &SqlitePool, tenant: TenantId, now: i64) -> Result<bool> {
    let lim = for_tenant(pool, tenant).await?;
    Ok(cloud_runs_used(pool, tenant, now).await? < lim.cloud_runs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn free_plan_is_the_tightest() {
        assert!(limits("free").tasks < limits("legacy_invite").tasks);
        assert!(limits("pro").credentials > limits("free").credentials);
        // 未知套餐按 Free，不授予宽额度
        assert_eq!(limits("nonsense").tasks, limits("free").tasks);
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
