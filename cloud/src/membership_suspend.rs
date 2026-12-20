//! 管理员暂停 / 恢复单个会员权益（方案 §5.1 / §10）。
//!
//! 实现：把该租户所有有效订阅（`status='active'` 且未到期，含尚未开始的顺延队列段）
//! 置为 `suspended` 并打上 `suspended_by_admin = 1`；恢复时只把管理员暂停的订阅置回
//! `active`（不会误恢复推荐反作弊撤销的奖励：它们同为 `suspended` 但该标记为 0）。
//!
//! `membership::effective_tier_in` 只认 `status='active'`，因此暂停后有效档位自然回落到
//! `tenants.plan` 对应档位（通常为 Free），无需改档位计算；历史档来自 `tenants.plan`，
//! 不属于订阅权益，不受暂停影响。

use anyhow::{Result, bail};
use sqlx::{SqliteConnection, SqlitePool};

use crate::audit;
use crate::bjtime;
use crate::membership::{self, Tier};
use crate::models::TenantId;
use crate::notices;

/// 一次暂停 / 恢复的结果（幂等返回）。
#[derive(Debug, Clone, serde::Serialize)]
pub struct SuspendOutcome {
    /// 操作后的目标状态：true = 处于管理员暂停中
    pub suspended: bool,
    /// 本次实际变更的订阅数（重复操作幂等为 0）
    pub changed: usize,
    /// 操作后按新档位核对时被暂停的云端任务数（暂停时）
    pub paused_tasks: usize,
    /// 操作后按新档位核对时解除暂停的云端任务数（恢复时）
    pub resumed_tasks: usize,
    /// 操作后的有效档位
    pub tier: String,
    /// 操作后的有效到期时间（没有有效订阅为 None）
    pub ends_at: Option<i64>,
}

/// 订阅剩余天数（向上取整，最少 1 天）。
fn remaining_days(ends_at: i64, now: i64) -> i64 {
    ((ends_at - now).max(0) + 86_399) / 86_400
}

async fn max_active_end(
    conn: &mut SqliteConnection,
    tenant: TenantId,
    now: i64,
) -> Result<Option<i64>> {
    let end: Option<i64> = sqlx::query_scalar(
        "SELECT MAX(ends_at) FROM subscriptions WHERE tenant_id = ? AND status = 'active' AND ends_at > ?",
    )
    .bind(tenant.0)
    .bind(now)
    .fetch_one(&mut *conn)
    .await?;
    Ok(end)
}

#[allow(clippy::too_many_arguments)]
async fn write_event(
    conn: &mut SqliteConnection,
    tenant: TenantId,
    tier: &str,
    days: i64,
    operator: &str,
    reason: &str,
    old_end: Option<i64>,
    new_end: Option<i64>,
    now: i64,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO membership_events \
         (tenant_id, kind, tier, days, order_no, operator, reason, old_end_at, new_end_at, created_at) \
         VALUES (?, 'adjust', ?, ?, '', ?, ?, ?, ?, ?)",
    )
    .bind(tenant.0)
    .bind(tier)
    .bind(days)
    .bind(operator)
    .bind(reason)
    .bind(old_end)
    .bind(new_end)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// 管理员暂停 / 恢复单个租户的会员权益。
///
/// - `suspend = true`：把该租户所有 `active` 且未到期的订阅置 `suspended`（含未来顺延段）；
/// - `suspend = false`：只恢复 `suspended_by_admin = 1` 且未到期的订阅，已过期的标记为 `expired`；
/// - 两种操作都要求填写 `note`（原因），写 `membership_events(adjust)`、`audit` 并给用户发站内通知；
/// - 暂停后立即按新档位核对云端任务暂停（超限任务暂停并释放排队预留），恢复后按额度自动解除暂停。
/// - 重复调用幂等：状态未变化时 `changed = 0`，不重复写流水、审计与通知。
pub async fn set_suspended(
    pool: &SqlitePool,
    operator: &str,
    tenant_id: i64,
    suspend: bool,
    note: &str,
    now: i64,
) -> Result<SuspendOutcome> {
    let note: String = note.trim().chars().take(200).collect();
    if note.is_empty() {
        bail!("必须填写{}原因", if suspend { "暂停" } else { "恢复" });
    }
    let tenant = TenantId(tenant_id);
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let who: Option<(bool,)> = sqlx::query_as("SELECT is_admin FROM tenants WHERE id = ?")
        .bind(tenant_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((is_admin,)) = who else {
        bail!("没有这个用户");
    };
    if is_admin {
        bail!("管理员账号不参与会员暂停");
    }
    let old_end = max_active_end(&mut tx, tenant, now).await?;

    let subs: Vec<(i64, String, i64)> = if suspend {
        sqlx::query_as(
            "SELECT id, tier, ends_at FROM subscriptions \
             WHERE tenant_id = ? AND status = 'active' AND ends_at > ? ORDER BY id",
        )
        .bind(tenant_id)
        .bind(now)
        .fetch_all(&mut *tx)
        .await?
    } else {
        // 已到期但仍挂着管理员暂停的订阅：顺手归入 expired，不再恢复
        sqlx::query(
            "UPDATE subscriptions SET status = 'expired', suspended_by_admin = 0, suspend_note = '' \
             WHERE tenant_id = ? AND status = 'suspended' AND suspended_by_admin = 1 AND ends_at <= ?",
        )
        .bind(tenant_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        sqlx::query_as(
            "SELECT id, tier, ends_at FROM subscriptions \
             WHERE tenant_id = ? AND status = 'suspended' AND suspended_by_admin = 1 AND ends_at > ? \
             ORDER BY id",
        )
        .bind(tenant_id)
        .bind(now)
        .fetch_all(&mut *tx)
        .await?
    };

    if subs.is_empty() {
        if suspend {
            let already_live: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM subscriptions \
                 WHERE tenant_id = ? AND status = 'suspended' AND suspended_by_admin = 1 AND ends_at > ?",
            )
            .bind(tenant_id)
            .bind(now)
            .fetch_one(&mut *tx)
            .await?;
            if already_live > 0 {
                // 幂等：已处于管理员暂停中
                tx.commit().await?;
                return current_outcome(pool, tenant, true, 0, now).await;
            }
            bail!("该用户当前没有生效中的付费订阅，无法暂停（历史档位不受影响）");
        }
        // 恢复幂等：没有管理员暂停中的订阅（或已到期归入 expired）视为已完成
        tx.commit().await?;
        return current_outcome(pool, tenant, false, 0, now).await;
    }

    if suspend {
        sqlx::query(
            "UPDATE subscriptions SET status = 'suspended', suspended_by_admin = 1, \
             suspended_at = ?, suspend_note = ? \
             WHERE tenant_id = ? AND status = 'active' AND ends_at > ?",
        )
        .bind(now)
        .bind(&note)
        .bind(tenant_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query(
            "UPDATE subscriptions SET status = 'active', suspended_by_admin = 0, \
             suspended_at = 0, suspend_note = '' \
             WHERE tenant_id = ? AND status = 'suspended' AND suspended_by_admin = 1 AND ends_at > ?",
        )
        .bind(tenant_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    let new_end = max_active_end(&mut tx, tenant, now).await?;
    let changed = subs.len();
    let reason = if suspend {
        format!("管理员暂停会员权益：{note}")
    } else {
        format!("管理员恢复会员权益：{note}")
    };
    for (_, tier, ends_at) in &subs {
        let days = remaining_days(*ends_at, now);
        write_event(
            &mut tx,
            tenant,
            tier,
            if suspend { -days } else { days },
            operator,
            &reason,
            old_end,
            new_end,
            now,
        )
        .await?;
    }
    tx.commit().await?;

    // 暂停：按回落后的档位核对任务（超限暂停并释放排队预留）；恢复：额度覆盖则解除暂停
    let (paused_tasks, resumed_tasks) =
        match crate::membership_downgrade::reconcile_manual(pool, tenant, now).await {
            Ok(summary) => (summary.paused, summary.resumed),
            Err(e) => {
                tracing::warn!(
                    "{}会员后核对任务失败 tenant={tenant_id}: {e:#}",
                    if suspend { "暂停" } else { "恢复" }
                );
                (0, 0)
            }
        };
    let mut outcome = current_outcome(pool, tenant, suspend, changed, now).await?;
    outcome.paused_tasks = paused_tasks;
    outcome.resumed_tasks = resumed_tasks;

    // 用户可见的状态说明（写原因），按本次操作时间区分 dedup
    let tiers_label: String = {
        let mut names: Vec<String> = Vec::new();
        for (_, tier_s, _) in &subs {
            let label = Tier::from_plan(tier_s)
                .map(|t| format!("{}（{}）", t.display_name(), t.subtitle()))
                .unwrap_or_else(|| tier_s.clone());
            if !names.contains(&label) {
                names.push(label);
            }
        }
        names.join("、")
    };
    if suspend {
        let body = format!(
            "管理员已暂停你的 {tiers_label} 会员权益，原因：{note}。暂停期间按 Free 档位执行，\
             原有剩余有效期保留，恢复后继续生效。{task_hint}如有疑问请联系管理员。",
            task_hint = if paused_tasks > 0 {
                format!(
                    "当前云端任务超出 Free 上限，已暂停 {paused_tasks} 个（不会删除，配置与凭据保留），\
                     可在「云端中心 → 会员」调整保留项。"
                )
            } else {
                String::new()
            }
        );
        let _ = notices::create(
            pool,
            tenant_id,
            "membership",
            &format!("suspend:{tenant_id}:{now}"),
            "会员权益已被暂停",
            &body,
            now,
        )
        .await;
    } else {
        let end_hint = outcome
            .ends_at
            .map(|e| format!("当前有效期至 {}。", bjtime::fmt_short(e)))
            .unwrap_or_default();
        let body = format!(
            "管理员已恢复你的 {tiers_label} 会员权益，原因：{note}。{end_hint}{resume_hint}",
            resume_hint = if resumed_tasks > 0 {
                format!("已解除 {resumed_tasks} 个暂停的云端任务。")
            } else {
                String::new()
            }
        );
        let _ = notices::create(
            pool,
            tenant_id,
            "membership",
            &format!("resume:{tenant_id}:{now}"),
            "会员权益已恢复",
            &body,
            now,
        )
        .await;
    }
    audit::record(
        pool,
        Some(tenant),
        operator,
        if suspend {
            "membership.suspend"
        } else {
            "membership.resume"
        },
        &format!(
            "{} {} 个订阅（{}）：{note}",
            if suspend { "暂停" } else { "恢复" },
            changed,
            tiers_label
        ),
    )
    .await?;
    Ok(outcome)
}

async fn current_outcome(
    pool: &SqlitePool,
    tenant: TenantId,
    suspend: bool,
    changed: usize,
    now: i64,
) -> Result<SuspendOutcome> {
    let tier = membership::effective_tier(pool, tenant, now).await?;
    let mut conn = pool.acquire().await?;
    let ends_at = max_active_end(&mut conn, tenant, now).await?;
    Ok(SuspendOutcome {
        suspended: suspend,
        changed,
        paused_tasks: 0,
        resumed_tasks: 0,
        tier: tier.as_str().to_string(),
        ends_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    async fn setup() -> (tempfile::TempDir, SqlitePool, TenantId) {
        let dir = tempfile::tempdir().unwrap();
        let pool = db::connect(&dir.path().join("s.db")).await.unwrap();
        let id = crate::auth::create_tenant(&pool, "s@example.com", "password-123", false)
            .await
            .unwrap();
        crate::settings::set(&pool, membership::ENABLED, "1")
            .await
            .unwrap();
        (dir, pool, id)
    }

    async fn grant(pool: &SqlitePool, tenant: TenantId, tier: Tier, days: i64, now: i64) {
        let mut tx = pool.begin().await.unwrap();
        crate::billing::grant_subscription(
            &mut tx,
            crate::billing::GrantSpec {
                tenant_id: tenant.0,
                tier,
                source: "grant",
                source_ref: &format!("test-{tier:?}-{now}"),
                base: 0,
                days,
                months: 0,
                now,
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    #[tokio::test]
    async fn suspend_falls_back_to_free_and_resume_restores() {
        let (_d, pool, tenant) = setup().await;
        let now = chrono::Utc::now().timestamp();
        grant(&pool, tenant, Tier::Plus, 30, now).await;
        assert_eq!(
            membership::effective_tier(&pool, tenant, now)
                .await
                .unwrap(),
            Tier::Plus
        );

        // 无原因拒绝
        let err = set_suspended(&pool, "admin@example.com", tenant.0, true, "  ", now)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("必须填写"));

        let first = set_suspended(&pool, "admin@example.com", tenant.0, true, "风险核查", now)
            .await
            .unwrap();
        assert!(first.suspended);
        assert_eq!(first.changed, 1);
        assert_eq!(first.tier, "free");
        assert_eq!(first.ends_at, None);
        assert_eq!(
            membership::effective_tier(&pool, tenant, now)
                .await
                .unwrap(),
            Tier::Free
        );

        // 幂等：重复暂停不重复变更
        let again = set_suspended(
            &pool,
            "admin@example.com",
            tenant.0,
            true,
            "风险核查",
            now + 1,
        )
        .await
        .unwrap();
        assert_eq!(again.changed, 0);
        assert!(again.suspended);
        let events: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM membership_events WHERE tenant_id = ? AND kind = 'adjust'",
        )
        .bind(tenant.0)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(events, 1);
        let notices_n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM user_notices WHERE tenant_id = ? AND title = '会员权益已被暂停'",
        )
        .bind(tenant.0)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(notices_n, 1);
        let audits: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM audit WHERE action = 'membership.suspend' AND tenant_id = ?",
        )
        .bind(tenant.0)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(audits, 1);

        // 恢复：回到 Plus，到期时间不变
        let back = set_suspended(
            &pool,
            "admin@example.com",
            tenant.0,
            false,
            "核查无误",
            now + 5,
        )
        .await
        .unwrap();
        assert!(!back.suspended);
        assert_eq!(back.changed, 1);
        assert_eq!(back.tier, "plus");
        assert!(back.ends_at.is_some());
        assert_eq!(
            membership::effective_tier(&pool, tenant, now + 5)
                .await
                .unwrap(),
            Tier::Plus
        );
        // 再次恢复幂等
        let noop = set_suspended(
            &pool,
            "admin@example.com",
            tenant.0,
            false,
            "核查无误",
            now + 6,
        )
        .await
        .unwrap();
        assert_eq!(noop.changed, 0);
    }

    #[tokio::test]
    async fn resume_does_not_revive_referral_revoked_subscription() {
        let (_d, pool, tenant) = setup().await;
        let now = chrono::Utc::now().timestamp();
        grant(&pool, tenant, Tier::Plus, 30, now).await;
        // 模拟推荐反作弊撤销：status='suspended' 但 suspended_by_admin = 0
        sqlx::query(
            "UPDATE subscriptions SET status = 'suspended', suspended_by_admin = 0, cancelled_at = ? WHERE tenant_id = ?",
        )
        .bind(now)
        .bind(tenant.0)
        .execute(&pool)
        .await
        .unwrap();
        // 管理员恢复不能把风控撤销的订阅拉回 active：幂等返回未变更
        let out = set_suspended(&pool, "admin@example.com", tenant.0, false, "误操作", now)
            .await
            .unwrap();
        assert_eq!(out.changed, 0);
        assert!(!out.suspended);
        let status: String =
            sqlx::query_scalar("SELECT status FROM subscriptions WHERE tenant_id = ?")
                .bind(tenant.0)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "suspended");
    }

    #[tokio::test]
    async fn suspend_pauses_over_limit_tasks_and_resume_restores_them() {
        let (_d, pool, tenant) = setup().await;
        let now = chrono::Utc::now().timestamp();
        sqlx::query(
            "INSERT INTO devices (id, tenant_id, name, token_hash, created_at) VALUES (1, ?, 'pc', 'x', 0)",
        )
        .bind(tenant.0)
        .execute(&pool)
        .await
        .unwrap();
        for i in 0..3 {
            sqlx::query(
                "INSERT INTO tasks (tenant_id, device_id, local_id, kind, name, executor, enabled, schedule_json, created_at, updated_at) \
                 VALUES (?, 1, ?, 'zepp-step', ?, 'cloud', 1, '{}', 0, 0)",
            )
            .bind(tenant.0)
            .bind(format!("t{i}"))
            .bind(format!("任务{i}"))
            .execute(&pool)
            .await
            .unwrap();
        }
        grant(&pool, tenant, Tier::Plus, 30, now).await;

        let out = set_suspended(&pool, "admin@example.com", tenant.0, true, "风控复核", now)
            .await
            .unwrap();
        assert_eq!(out.changed, 1);
        assert_eq!(out.paused_tasks, 2, "Free 上限 1 个，超出的 2 个暂停");
        let paused: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM tasks WHERE tenant_id = ? AND paused = 1")
                .bind(tenant.0)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(paused, 2);

        let back = set_suspended(
            &pool,
            "admin@example.com",
            tenant.0,
            false,
            "复核通过",
            now + 1,
        )
        .await
        .unwrap();
        assert_eq!(back.changed, 1);
        assert_eq!(back.resumed_tasks, 2);
        let paused: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM tasks WHERE tenant_id = ? AND paused = 1")
                .bind(tenant.0)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(paused, 0);
    }

    #[tokio::test]
    async fn suspend_rejects_missing_admin_and_unknown_tenant() {
        let (_d, pool, _tenant) = setup().await;
        let now = chrono::Utc::now().timestamp();
        let err = set_suspended(&pool, "admin@example.com", 999_999, true, "x", now)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("没有这个用户"));
        let admin_id = crate::auth::create_tenant(&pool, "a@example.com", "password-123", true)
            .await
            .unwrap();
        let err = set_suspended(&pool, "a@example.com", admin_id.0, true, "x", now)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("管理员账号"));
    }
}
