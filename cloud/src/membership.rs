//! 会员档位与有效权益。
//!
//! 方案见 `docs/云端付费会员制方案.md`：五档 Free / Starter / Plus / Pro / Max，
//! 旧套餐编码只用于兼容。管理员永久权益沿用 LegacyInvite 的额度和协议值。
//!
//! 普通用户按当前有效订阅取最高档，无有效订阅按 Free。
//! `membership_enabled` 开关（settings 表）打开前，Free 档沿用旧额度（10 任务 / 5 凭据），
//! 避免免费档收紧在赠送活动上线前先伤到存量用户。

use anyhow::Result;
use sqlx::{SqliteConnection, SqlitePool};

use crate::models::TenantId;
use crate::quota::Limits;

/// 会员开关：`"1"` 打开新档位与订阅权益；未设置/其他值按旧固定档位执行。
pub const ENABLED: &str = "membership_enabled";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    Free,
    Starter,
    Plus,
    Pro,
    Max,
    LegacyPro,
    LegacyInvite,
}

impl Tier {
    pub(crate) fn base(is_admin: bool) -> Tier {
        if is_admin {
            Tier::LegacyInvite
        } else {
            Tier::Free
        }
    }

    // 历史套餐可能来自旧库默认值，不能作为订阅发放永久权益。
    pub(crate) fn from_subscription(value: &str) -> Option<Tier> {
        Self::from_plan(value)
            .filter(|tier| matches!(tier, Tier::Starter | Tier::Plus | Tier::Pro | Tier::Max))
    }

    pub fn from_plan(plan: &str) -> Option<Tier> {
        match plan {
            "free" => Some(Tier::Free),
            "starter" => Some(Tier::Starter),
            "plus" => Some(Tier::Plus),
            "pro" => Some(Tier::Pro),
            "max" => Some(Tier::Max),
            "legacy_pro" => Some(Tier::LegacyPro),
            "legacy_invite" => Some(Tier::LegacyInvite),
            // 迁移前遗留值：老库或旧代码直接插入的默认值，按历史最宽档兜底（迁移会改写为 legacy_invite）
            "invite" => Some(Tier::LegacyInvite),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Tier::Free => "free",
            Tier::Starter => "starter",
            Tier::Plus => "plus",
            Tier::Pro => "pro",
            Tier::Max => "max",
            Tier::LegacyPro => "legacy_pro",
            Tier::LegacyInvite => "legacy_invite",
        }
    }

    /// 档位排序：用于比较有效订阅。
    pub fn rank(self) -> u8 {
        match self {
            Tier::Free => 0,
            Tier::Starter => 1,
            Tier::Plus => 2,
            Tier::Pro => 3,
            Tier::LegacyPro => 4,
            Tier::Max => 5,
            Tier::LegacyInvite => 6,
        }
    }

    /// 英文主名（界面展示用；中文旧名见 `subtitle`）。
    pub fn display_name(self) -> &'static str {
        match self {
            Tier::Free => "Free",
            Tier::Starter => "Starter",
            Tier::Plus => "Plus",
            Tier::Pro => "Pro",
            Tier::Max => "Max",
            Tier::LegacyPro => "Legacy Pro",
            Tier::LegacyInvite => "Legacy Invite",
        }
    }

    /// 中文副标题（旧档位名）。
    pub fn subtitle(self) -> &'static str {
        match self {
            Tier::Free => "免费版",
            Tier::Starter => "轻享版",
            Tier::Plus => "个人版",
            Tier::Pro => "畅享版",
            Tier::Max => "专业版",
            Tier::LegacyPro => "历史 Pro",
            Tier::LegacyInvite => "历史邀请档",
        }
    }

    /// 月付原价，单位：分。
    pub fn monthly_price_cents(self) -> i64 {
        match self {
            Tier::Free => 0,
            Tier::Starter => 390,
            Tier::Plus => 690,
            Tier::Pro => 1290,
            Tier::Max => 2490,
            Tier::LegacyPro | Tier::LegacyInvite => 0,
        }
    }

    /// 档位对应额度。历史档按迁移前 `quota.rs` 的窄口径保留；
    /// 设备、日志保留、通知渠道等字段先落在这里，具体拦截在后续批次接入。
    pub fn limits(self) -> Limits {
        match self {
            Tier::Free => Limits {
                tasks: 1,
                credentials: 3,
                cloud_runs: 30,
                devices: 1,
                log_retention_days: 7,
                webhook: false,
                batch_create: false,
                // 云端 AI 每日请求次数：与每日云端执行同阶梯，免费可用、高档更宽
                ai_daily_limit: 30,
                support_hours: 0,
            },
            Tier::Starter => Limits {
                tasks: 5,
                credentials: 8,
                cloud_runs: 80,
                devices: 1,
                log_retention_days: 15,
                webhook: false,
                batch_create: false,
                ai_daily_limit: 80,
                support_hours: 0,
            },
            Tier::Plus => Limits {
                tasks: 15,
                credentials: 20,
                cloud_runs: 200,
                devices: 3,
                log_retention_days: 30,
                webhook: true,
                batch_create: true,
                ai_daily_limit: 200,
                support_hours: 0,
            },
            Tier::Pro => Limits {
                tasks: 40,
                credentials: 50,
                cloud_runs: 400,
                devices: 5,
                log_retention_days: 60,
                webhook: true,
                batch_create: true,
                ai_daily_limit: 400,
                support_hours: 0,
            },
            Tier::Max => Limits {
                tasks: 100,
                credentials: 100,
                cloud_runs: 800,
                devices: 10,
                log_retention_days: 90,
                webhook: true,
                batch_create: true,
                ai_daily_limit: 800,
                support_hours: 0,
            },
            Tier::LegacyPro => Limits {
                tasks: 50,
                credentials: 20,
                cloud_runs: 300,
                devices: 5,
                log_retention_days: 60,
                webhook: true,
                batch_create: true,
                ai_daily_limit: 300,
                support_hours: 0,
            },
            Tier::LegacyInvite => Limits {
                tasks: 100,
                credentials: 50,
                cloud_runs: 500,
                devices: 10,
                log_retention_days: 90,
                webhook: true,
                batch_create: true,
                ai_daily_limit: 500,
                support_hours: 0,
            },
        }
    }
}

/// 开关关闭时 Free 档保持旧额度（10 任务 / 5 凭据 / 30 次），赠送活动上线后再打开。
fn legacy_free_limits() -> Limits {
    Limits {
        tasks: 10,
        credentials: 5,
        cloud_runs: 30,
        devices: 1,
        log_retention_days: 7,
        webhook: false,
        batch_create: false,
        // 0 = 不按档位：会员开关关闭时 Free 的 AI 额度沿用全局 TIMERBOX_AI_DAILY_LIMIT
        ai_daily_limit: 0,
        support_hours: 0,
    }
}

/// 免费档收紧前沿用旧额度时，`plan` 对应的实际额度。
pub fn limits_for(tier: Tier, enabled: bool) -> Limits {
    if !enabled && tier == Tier::Free {
        return legacy_free_limits();
    }
    tier.limits()
}

/// 通知渠道权限：Webhook 只对付费档（Starter 及以上）与历史档开放（方案 §3.2）。
/// 开关关闭时 Free 视为允许旧行为（沿用存量配置），打开后 Free 不再新增 Webhook。
pub async fn webhook_allowed(pool: &SqlitePool, tenant: TenantId) -> Result<bool> {
    let now = chrono::Utc::now().timestamp();
    let mut conn = pool.acquire().await?;
    let on = enabled_in(&mut conn).await?;
    // 开关关闭时也走 effective_limits_in：观察模式要记录「打开后会怎样」，
    // 提前 return 会让这条路径在灰度评估里变成盲区。
    let limit = effective_limits_in(&mut conn, tenant, now).await?;
    Ok(if on { limit.webhook } else { true })
}

/// 多账号批量创建与错峰权限：Plus 及以上（方案 §3.2）。
/// 开关关闭时不拦截（灰度前保持旧行为）。
pub async fn batch_create_allowed(pool: &SqlitePool, tenant: TenantId) -> Result<bool> {
    let now = chrono::Utc::now().timestamp();
    let mut conn = pool.acquire().await?;
    let on = enabled_in(&mut conn).await?;
    // 同 webhook_allowed：开关关闭时也要让观察模式记录差异
    let limit = effective_limits_in(&mut conn, tenant, now).await?;
    Ok(if on { limit.batch_create } else { true })
}

/// 官方云端 AI 每日请求上限（按有效档位：Free 30 / Starter 80 / Plus 200 / Pro 400 / Max 800，
/// 历史档沿用各自每日执行阶梯 300 / 500）。返回 0 表示不按档位，调用方沿用全局默认上限；
/// 会员开关关闭时 Free 即为 0，保持灰度前的旧行为。
pub async fn ai_daily_limit(pool: &SqlitePool, tenant: TenantId, now: i64) -> Result<i64> {
    let mut conn = pool.acquire().await?;
    let limit = effective_limits_in(&mut conn, tenant, now).await?;
    Ok(limit.ai_daily_limit)
}

/// 明细日志保留天数（按有效档位；开关关闭时 Free 按 7 天）。
pub async fn log_retention_days(pool: &SqlitePool, tenant: TenantId, now: i64) -> Result<i64> {
    let mut conn = pool.acquire().await?;
    let limit = effective_limits_in(&mut conn, tenant, now).await?;
    Ok(limit.log_retention_days.max(1))
}

/// 会员开关是否打开。
pub async fn enabled_in(conn: &mut SqliteConnection) -> Result<bool> {
    let v: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
        .bind(ENABLED)
        .fetch_optional(&mut *conn)
        .await?;
    Ok(v.as_deref() == Some("1"))
}

pub async fn enabled(pool: &SqlitePool) -> Result<bool> {
    let mut conn = pool.acquire().await?;
    enabled_in(&mut conn).await
}

/// 只读取当前角色，避免历史套餐在降级或管理员撤权后重新生效。
pub(crate) async fn base_tier_in(conn: &mut SqliteConnection, tenant: TenantId) -> Result<Tier> {
    let admin: Option<bool> = sqlx::query_scalar("SELECT is_admin = 1 FROM tenants WHERE id = ?")
        .bind(tenant.0)
        .fetch_optional(&mut *conn)
        .await?;
    Ok(Tier::base(admin.unwrap_or(false)))
}

/// 顺延和续费看完整队列（含待生效段）；历史档和无效区间不能占用时长。
pub(crate) async fn queue_end(
    conn: &mut SqliteConnection,
    tenant: TenantId,
    now: i64,
) -> Result<Option<i64>> {
    let end: Option<i64> = sqlx::query_scalar(
        "SELECT MAX(ends_at) FROM subscriptions WHERE tenant_id = ? AND status = 'active' \
         AND tier IN ('starter','plus','pro','max') AND ends_at > ? AND ends_at > starts_at",
    )
    .bind(tenant.0)
    .bind(now)
    .fetch_one(&mut *conn)
    .await?;
    Ok(end)
}

pub async fn effective_tier_in(
    conn: &mut SqliteConnection,
    tenant: TenantId,
    now: i64,
) -> Result<Tier> {
    let base = base_tier_in(conn, tenant).await?;
    if base != Tier::Free {
        return Ok(base);
    }
    let subs: Vec<String> = sqlx::query_scalar(
        "SELECT tier FROM subscriptions \
         WHERE tenant_id = ? AND status = 'active' AND starts_at <= ? AND ends_at > ?",
    )
    .bind(tenant.0)
    .bind(now)
    .bind(now)
    .fetch_all(&mut *conn)
    .await?;
    Ok(subs
        .iter()
        .filter_map(|tier| Tier::from_subscription(tier))
        .max_by_key(|tier| tier.rank())
        .unwrap_or(base))
}

pub async fn effective_tier(pool: &SqlitePool, tenant: TenantId, now: i64) -> Result<Tier> {
    let mut conn = pool.acquire().await?;
    effective_tier_in(&mut conn, tenant, now).await
}

/// 有效额度：有效档位 + 会员开关（关闭时 Free 沿用旧额度）。
pub async fn effective_limits_in(
    conn: &mut SqliteConnection,
    tenant: TenantId,
    now: i64,
) -> Result<Limits> {
    limits_in(conn, tenant, now, false).await
}

/// 仅凭据和任务交接可临时预留体验名额，其余接口始终返回实际生效权益。
pub(crate) async fn limits_in(
    conn: &mut SqliteConnection,
    tenant: TenantId,
    now: i64,
    staging: bool,
) -> Result<Limits> {
    let tier = effective_tier_in(conn, tenant, now).await?;
    let on = enabled_in(conn).await?;
    if tier == Tier::Free
        && let Some(limits) = crate::trial::limits(conn, tenant, now, staging).await?
    {
        return Ok(limits);
    }
    let actual = limits_for(tier, on);
    if !on {
        // 观察模式（方案 §11 第一阶段）：开关关闭时只记录新旧额度差异，实际仍用旧口径。
        // 写入失败（如只读连接）直接忽略，绝不影响配额检查。
        let shadow = limits_for(tier, true);
        let day = crate::bjtime::date_of(now)
            .map(|d| d.format("%Y-%m-%d").to_string())
            .unwrap_or_default();
        let _ =
            crate::membership_shadow::record_diffs(conn, tenant, &day, now, &actual, &shadow).await;
    }
    Ok(actual)
}

/// 把默认档位写入 `membership_plans`（幂等；管理员手改过的行不覆盖）。
/// 代码里的常量仍是配额唯一来源，表只用于展示与后续运营页。
pub async fn seed_plans(pool: &SqlitePool) -> Result<()> {
    let tiers = [
        Tier::Free,
        Tier::Starter,
        Tier::Plus,
        Tier::Pro,
        Tier::Max,
        Tier::LegacyPro,
        Tier::LegacyInvite,
    ];
    for tier in tiers {
        let l = tier.limits();
        sqlx::query(
            "INSERT INTO membership_plans (tier, display_name, subtitle, monthly_price, \
             max_tasks, max_accounts, max_devices, daily_runs, log_retention_days, \
             allow_webhook, allow_batch, ai_daily_limit, support_hours, enabled, sort_order, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, 0) \
             ON CONFLICT(tier) DO NOTHING",
        )
        .bind(tier.as_str())
        .bind(tier.display_name())
        .bind(tier.subtitle())
        .bind(tier.monthly_price_cents())
        .bind(l.tasks)
        .bind(l.credentials)
        .bind(l.devices)
        .bind(l.cloud_runs)
        .bind(l.log_retention_days)
        .bind(i64::from(l.webhook))
        .bind(i64::from(l.batch_create))
        .bind(l.ai_daily_limit)
        .bind(l.support_hours)
        .bind(tier.rank() as i64)
        .execute(pool)
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_plan_falls_back_to_free_not_wide_default() {
        assert_eq!(Tier::from_plan("whatever"), None);
        assert_eq!(Tier::from_plan("invite"), Some(Tier::LegacyInvite));
        assert_eq!(Tier::from_plan("legacy_invite"), Some(Tier::LegacyInvite));
        assert_eq!(Tier::from_plan("pro"), Some(Tier::Pro));
        assert_eq!(Tier::from_plan("legacy_pro"), Some(Tier::LegacyPro));
    }

    #[test]
    fn matrix_matches_the_plan_doc() {
        let free = Tier::Free.limits();
        assert_eq!((free.tasks, free.credentials, free.cloud_runs), (1, 3, 30));
        let starter = Tier::Starter.limits();
        assert_eq!(
            (starter.tasks, starter.credentials, starter.cloud_runs),
            (5, 8, 80)
        );
        let plus = Tier::Plus.limits();
        assert_eq!(
            (plus.tasks, plus.credentials, plus.cloud_runs),
            (15, 20, 200)
        );
        let pro = Tier::Pro.limits();
        assert_eq!((pro.tasks, pro.credentials, pro.cloud_runs), (40, 50, 400));
        let max = Tier::Max.limits();
        assert_eq!(
            (max.tasks, max.credentials, max.cloud_runs),
            (100, 100, 800)
        );
        // 历史档保持迁移前额度
        let lp = Tier::LegacyPro.limits();
        assert_eq!((lp.tasks, lp.credentials, lp.cloud_runs), (50, 20, 300));
        let li = Tier::LegacyInvite.limits();
        assert_eq!((li.tasks, li.credentials, li.cloud_runs), (100, 50, 500));
        // 开关关闭时 Free 保持旧额度
        assert_eq!(limits_for(Tier::Free, false).tasks, 10);
        assert_eq!(limits_for(Tier::Free, false).credentials, 5);
        assert_eq!(limits_for(Tier::Free, true).tasks, 1);
        // 付费档不受开关影响
        assert_eq!(limits_for(Tier::Plus, false).tasks, 15);
        // 云端 AI 次数：Free 30 / Starter 80 / Plus 200 / Pro 400 / Max 800；历史档沿用每日执行阶梯
        assert_eq!(Tier::Free.limits().ai_daily_limit, 30);
        assert_eq!(Tier::Starter.limits().ai_daily_limit, 80);
        assert_eq!(Tier::Plus.limits().ai_daily_limit, 200);
        assert_eq!(Tier::Pro.limits().ai_daily_limit, 400);
        assert_eq!(Tier::Max.limits().ai_daily_limit, 800);
        assert_eq!(Tier::LegacyPro.limits().ai_daily_limit, 300);
        assert_eq!(Tier::LegacyInvite.limits().ai_daily_limit, 500);
        // 开关关闭时 Free 不按档位（0），沿用全局默认上限
        assert_eq!(limits_for(Tier::Free, false).ai_daily_limit, 0);
        assert_eq!(limits_for(Tier::Free, true).ai_daily_limit, 30);
        // 人工支持已废弃：所有档位字段保留为 0，不再承诺
        for tier in tiers_all() {
            assert_eq!(tier.limits().support_hours, 0, "{:?}", tier);
        }
    }

    fn tiers_all() -> [Tier; 7] {
        [
            Tier::Free,
            Tier::Starter,
            Tier::Plus,
            Tier::Pro,
            Tier::Max,
            Tier::LegacyPro,
            Tier::LegacyInvite,
        ]
    }
}
