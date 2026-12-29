//! 赠送活动（方案 §3.8）：新用户注册赠 1 个月 Starter；上线前老用户首发赠 1 个月 Plus。
//!
//! 规则：
//! - 老用户 = 活动生效时间（`launch_gift_cutoff`，首次执行时写入 settings 并固定）之前注册的租户；
//! - 管理员、已封禁、占位/测试邮箱不自动参与；
//! - 每租户每批次只入账一次（`membership_grants` 唯一约束 + `grant_subscription` 幂等）；
//! - 注册赠送只在会员开关打开后生效：开关关闭时 Free 仍按旧额度（10 任务）执行，
//!   若这时发了 Starter（5 任务）反而会把新用户的额度变小。
//! - 赠送不创建订单、不扣款、不占首购资格；入账后写站内通知（由 `grant_batch` 完成）。

use anyhow::Result;
use serde_json::{Value, json};
use sqlx::SqlitePool;

use crate::membership::{self, Tier};
use crate::membership_ops::{self, GrantBatch};
use crate::models::TenantId;
use crate::settings;

/// 老用户首发赠送批次（唯一，重跑幂等）。
pub const LAUNCH_BATCH: &str = "launch_gift_2026";
/// 新用户注册赠送批次。
pub const REGISTER_BATCH: &str = "register_gift_2026";
/// 活动生效时间（Unix 秒）：首次执行首发赠送时写入并固定。
pub const LAUNCH_CUTOFF: &str = "launch_gift_cutoff";
/// 首发赠送：老用户 1 个月 Plus。
pub const LAUNCH_TIER: Tier = Tier::Plus;
pub const LAUNCH_MONTHS: i64 = 1;
/// 注册赠送：1 个月 Starter。
pub const REGISTER_TIER: Tier = Tier::Starter;
pub const REGISTER_MONTHS: i64 = 1;

/// 占位/测试邮箱：不自动参与赠送（`@example.com` / `.invalid` / `@test.local` 等）。
pub fn is_test_email(email: &str) -> bool {
    let e = email.trim().to_ascii_lowercase();
    let Some((_, domain)) = e.split_once('@') else {
        return true;
    };
    domain == "example.com"
        || domain.ends_with(".example.com")
        || domain == "example.org"
        || domain == "example.net"
        || domain.ends_with(".invalid")
        || domain == "test.local"
        || domain == "localhost"
}

/// 老用户首发赠送结果。
#[derive(Debug, Clone, serde::Serialize)]
pub struct LaunchGiftResult {
    /// 活动生效时间（早于它注册的老用户参与）
    pub cutoff: i64,
    /// 符合条件的租户 id（已去重，不含已发放过的）
    pub eligible: Vec<i64>,
    /// 已在同一批次发放过、本次跳过的租户数
    pub already_granted: i64,
    /// 本次实际发放成功数（dry_run 时为 0）
    pub granted: usize,
    /// 本次失败/跳过的数量（dry_run 时为 0）
    pub skipped: usize,
    pub dry_run: bool,
}

/// 计算符合条件的首发赠送对象（不发放）：普通、正常状态、非测试邮箱、注册早于 cutoff，
/// 且尚未在本批次拿到过赠送。
pub async fn launch_gift_eligible(pool: &SqlitePool, cutoff: i64) -> Result<(Vec<i64>, i64)> {
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT id, email FROM tenants \
         WHERE is_admin = 0 AND status = 'active' AND created_at < ? \
           AND NOT EXISTS (SELECT 1 FROM membership_grants g WHERE g.tenant_id = tenants.id AND g.batch_key = ?) \
         ORDER BY id",
    )
    .bind(cutoff)
    .bind(REGISTER_BATCH)
    .fetch_all(pool)
    .await?;
    let mut eligible = Vec::new();
    let mut already = 0_i64;
    for (id, email) in rows {
        if is_test_email(&email) {
            continue;
        }
        let granted: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM membership_grants WHERE batch_key = ? AND tenant_id = ?",
        )
        .bind(LAUNCH_BATCH)
        .bind(id)
        .fetch_one(pool)
        .await?;
        if granted > 0 {
            already += 1;
            continue;
        }
        eligible.push(id);
    }
    Ok((eligible, already))
}

/// 活动生效时间：库里已有就用库里的，否则用 `fallback` 并写回（只在真正执行时写）。
pub async fn launch_cutoff(pool: &SqlitePool, fallback: i64) -> Result<i64> {
    if let Some(v) = settings::get(pool, LAUNCH_CUTOFF).await? {
        if let Ok(ts) = v.trim().parse::<i64>() {
            if ts > 0 {
                return Ok(ts);
            }
        }
    }
    Ok(fallback)
}

/// 首发赠送：预览（`dry_run = true`）或执行。执行时固定活动生效时间（首次），
/// 再走 `grant_batch`（按 `(LAUNCH_BATCH, tenant_id)` 幂等），并写审计。
pub async fn run_launch_gift(
    pool: &SqlitePool,
    operator: &str,
    now: i64,
    dry_run: bool,
) -> Result<LaunchGiftResult> {
    let cutoff = launch_cutoff(pool, now).await?;
    let (eligible, already_granted) = launch_gift_eligible(pool, cutoff).await?;
    if dry_run {
        return Ok(LaunchGiftResult {
            cutoff,
            eligible,
            already_granted,
            granted: 0,
            skipped: 0,
            dry_run: true,
        });
    }
    if settings::get(pool, LAUNCH_CUTOFF).await?.is_none() {
        settings::set(pool, LAUNCH_CUTOFF, &now.to_string()).await?;
    }
    let (granted, skipped) = membership_ops::grant_batch(
        pool,
        GrantBatch {
            operator,
            batch_key: LAUNCH_BATCH,
            tier: LAUNCH_TIER,
            months: LAUNCH_MONTHS,
            days: 0,
            tenant_ids: &eligible,
            reason: "上线首发福利：免费版任务上限收紧为 1 个，老用户过渡补偿",
        },
    )
    .await?;
    crate::audit::record(
        pool,
        None,
        operator,
        "membership.gift.launch",
        &format!(
            "{LAUNCH_BATCH} → {} 1 个月 ok={granted} skip={skipped} 已发过={already_granted}",
            LAUNCH_TIER.as_str()
        ),
    )
    .await?;
    Ok(LaunchGiftResult {
        cutoff,
        eligible,
        already_granted,
        granted,
        skipped,
        dry_run: false,
    })
}

/// 新注册赠送：成功后（事务外调用）给新租户发 1 个月 Starter。
/// 只在会员开关打开时赠；幂等（同租户重复调用跳过）；失败只记日志，不影响注册结果。
pub async fn grant_register_gift(pool: &SqlitePool, tenant: TenantId, _now: i64) -> Result<bool> {
    if !membership::enabled(pool).await? || crate::trial::enabled(pool).await? {
        return Ok(false);
    }
    let exists: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM membership_grants WHERE batch_key = ? AND tenant_id = ?",
    )
    .bind(REGISTER_BATCH)
    .bind(tenant.0)
    .fetch_one(pool)
    .await?;
    if exists > 0 {
        return Ok(false);
    }
    let (ok, _skipped) = membership_ops::grant_batch(
        pool,
        GrantBatch {
            operator: "system",
            batch_key: REGISTER_BATCH,
            tier: REGISTER_TIER,
            months: REGISTER_MONTHS,
            days: 0,
            tenant_ids: &[tenant.0],
            reason: "新用户注册福利：1 个月 Starter",
        },
    )
    .await?;
    if ok > 0 {
        let _ = crate::audit::record(
            pool,
            Some(tenant),
            "system",
            "membership.gift.register",
            &format!("{REGISTER_BATCH} → {} 1 个月", REGISTER_TIER.as_str()),
        )
        .await;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// 某租户是否拿到过注册赠礼（`register_gift_2026` 批次），以及对应档位、时长与到期时间。
/// 没有发放记录返回 `None`。供 `/api/app/membership` 与注册响应共用。
pub async fn register_gift_value(pool: &SqlitePool, tenant: TenantId, now: i64) -> Option<Value> {
    let row: Option<(String, i64, i64, bool, bool)> = sqlx::query_as(
        "SELECT g.tier, g.months, COALESCE(s.ends_at, g.ends_at), \
                COALESCE(s.status = 'active' AND s.starts_at <= ? AND s.ends_at > ?, 0), \
                COALESCE(s.status = 'suspended' AND s.suspended_by_admin = 1 AND s.ends_at > ?, 0) \
         FROM membership_grants g LEFT JOIN subscriptions s ON s.tenant_id = g.tenant_id \
           AND s.source = 'grant' AND s.source_ref = g.batch_key || ':' || g.tenant_id AND s.tier = g.tier \
         WHERE g.tenant_id = ? AND g.batch_key = ? AND g.status = 'granted'",
    )
    .bind(now)
    .bind(now)
    .bind(now)
    .bind(tenant.0)
    .bind(REGISTER_BATCH)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();
    row.map(|(tier_raw, months, end_at, active, suspended)| {
        let t = Tier::from_plan(&tier_raw).unwrap_or(REGISTER_TIER);
        json!({
            "granted": true,
            "tier": t.as_str(),
            "tier_name": t.display_name(),
            "tier_subtitle": t.subtitle(),
            "months": months,
            "end_at": end_at,
            "active": active,
            "suspended": suspended,
        })
    })
}

/// 首发赠送批次进度（管理端概览用）。
#[derive(Debug, Clone, serde::Serialize, Default)]
pub struct LaunchGiftStatus {
    pub batch_key: String,
    pub cutoff: Option<i64>,
    pub granted: i64,
    pub failed: i64,
    pub last_at: Option<i64>,
}

pub async fn launch_status(pool: &SqlitePool) -> Result<LaunchGiftStatus> {
    let cutoff = settings::get(pool, LAUNCH_CUTOFF)
        .await?
        .and_then(|v| v.trim().parse::<i64>().ok());
    let (granted, failed, last_at): (i64, i64, Option<i64>) = sqlx::query_as(
        "SELECT COALESCE(SUM(CASE WHEN status = 'granted' THEN 1 ELSE 0 END), 0), \
                COALESCE(SUM(CASE WHEN status = 'failed' THEN 1 ELSE 0 END), 0), \
                MAX(created_at) FROM membership_grants WHERE batch_key = ?",
    )
    .bind(LAUNCH_BATCH)
    .fetch_one(pool)
    .await?;
    Ok(LaunchGiftStatus {
        batch_key: LAUNCH_BATCH.to_string(),
        cutoff,
        granted,
        failed,
        last_at,
    })
}
