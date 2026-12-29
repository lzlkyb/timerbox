//! 会员到期降级（方案 §5.3）：到期提醒受影响任务、保留项选择、超限暂停与续费恢复。
//!
//! 规则：
//! - 到期（或档位下调）后按当前有效档位的 `tasks` 上限核对租户的云端任务；
//! - 未超出上限：不暂停，照常执行；
//! - 超出上限：用户显式标记保留的任务（`tasks.keep = 1`）优先保留：先按保留项，
//!   再按 `enabled` 优先补齐；超出部分暂停（`tasks.paused = 1`），
//!   不静默删任务、不随机保留；
//! - 一个都没选且任务数超出：按上述顺序截断并暂停超出项，并写站内通知提示用户选择；
//! - 用户提交保留项后：按选择重算暂停状态；
//! - 会员恢复（有效档位额度 ≥ 当前云端任务数）时自动解除全部暂停，不集中补跑
//!   （调度器只从当前时间往后排期，不会补跑错过的时点）。

use anyhow::Result;
use sqlx::{SqliteConnection, SqlitePool};

use crate::audit;
use crate::bjtime;
use crate::membership::{self, Tier};
use crate::models::TenantId;
use crate::notices;

/// 每个租户保留项最多选择多少条（防止提交超大列表）。
pub const MAX_KEEP: usize = 500;

/// 一条云端任务（降级核对与 UI 共用）。
#[derive(Debug, Clone)]
struct CloudTask {
    id: i64,
    local_id: String,
    name: String,
    kind: String,
    device_id: Option<i64>,
    device_name: String,
    enabled: bool,
    keep: bool,
    paused: bool,
}

/// 受降级影响的一条云端任务（API 展示用）。
#[derive(Debug, Clone, serde::Serialize)]
pub struct DowngradeTask {
    pub local_id: String,
    pub name: String,
    pub kind: String,
    pub device_id: Option<i64>,
    pub device_name: String,
    pub enabled: bool,
    /// 用户显式选择保留
    pub keep: bool,
    pub paused: bool,
    /// 按当前额度与保留顺序，这条任务是否在保留名单内（不被暂停）
    pub kept: bool,
}

/// 当前租户的降级状态：会员中心展示「到期后受影响的任务」与保留项选择。
#[derive(Debug, Clone, serde::Serialize)]
pub struct DowngradeState {
    pub tier: String,
    pub tier_name: String,
    /// 当前有效档位的云端任务上限
    pub limit_tasks: i64,
    /// 当前云端任务总数
    pub cloud_tasks: i64,
    /// 若现在降级到当前额度，会被暂停的任务数
    pub will_pause: i64,
    /// 当前已暂停的任务数
    pub paused_now: i64,
    /// 当前是否存在超限（任务数 > 上限）
    pub over_limit: bool,
    /// 当前有效到期时间（无订阅为 None）
    pub current_period_end: Option<i64>,
    /// 最近一次到期时间（`tenants.expired_at`，未过期过为 None）
    pub expired_at: Option<i64>,
    /// 到期后配置与凭据的保留截止时间（到期 + 30 天，方案 §5.3）
    pub keep_until: Option<i64>,
    /// 当前是否仍在保留窗口内（过期 30 天内续费可保留原配置与凭据）
    pub within_keep_window: bool,
    /// 到期（或无有效订阅）后回落的档位与上限（到期提醒 / 到期前卡片用）
    pub expiry_tier: String,
    pub expiry_tier_name: String,
    pub expiry_limit_tasks: i64,
    pub expiry_limit_accounts: i64,
    pub expiry_limit_runs: i64,
    /// 按当前任务与保留顺序，到期后会被暂停的任务数
    pub expiry_will_pause: i64,
    /// 当前云端账号数，以及到期后超出上限的账号数（超额账号不删除，只是不能再新增）
    pub expiry_accounts: i64,
    pub expiry_affected_accounts: i64,
    pub tasks: Vec<DowngradeTask>,
}

/// 到期影响评估（到期提醒与到期前卡片用）：按到期后回落的档位核算任务与账号。
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct ExpiryImpact {
    /// 回落后档位（普通用户为 free）
    pub tier: String,
    pub tier_name: String,
    pub limit_tasks: i64,
    pub limit_accounts: i64,
    pub limit_runs: i64,
    /// 当前云端任务总数
    pub cloud_tasks: i64,
    /// 到期后因超出上限会被暂停的任务数（按保留顺序 keep 优先、启用优先）
    pub affected_tasks: i64,
    /// 当前云端账号数
    pub accounts: i64,
    /// 到期后超出账号上限的数量
    pub affected_accounts: i64,
}

/// 到期后配置与凭据至少保留的天数（方案 §5.3 / §3.4：过期 30 天内续费保留原配置与凭据）。
pub const KEEP_DAYS: i64 = 30;

fn tier_name(tier: Tier) -> String {
    format!("{}（{}）", tier.display_name(), tier.subtitle())
}

/// `(id, local_id, name, kind, device_id, device_name, enabled, keep, paused)`
type CloudTaskRow = (
    i64,
    String,
    String,
    String,
    Option<i64>,
    String,
    bool,
    bool,
    bool,
);

async fn cloud_tasks(db: &mut SqliteConnection, tenant: TenantId) -> Result<Vec<CloudTask>> {
    let rows: Vec<CloudTaskRow> = sqlx::query_as(
        "SELECT t.id, t.local_id, t.name, t.kind, t.device_id, COALESCE(d.name, ''), \
                    t.enabled, t.keep, t.paused \
             FROM tasks t LEFT JOIN devices d ON d.id = t.device_id AND d.tenant_id = t.tenant_id \
             WHERE t.tenant_id = ? AND t.executor = 'cloud' \
             ORDER BY t.keep DESC, t.enabled DESC, COALESCE(d.name, ''), t.name, t.local_id, t.id",
    )
    .bind(tenant.0)
    .fetch_all(&mut *db)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, local_id, name, kind, device_id, device_name, enabled, keep, paused)| CloudTask {
                id,
                local_id,
                name,
                kind,
                device_id,
                device_name,
                enabled,
                keep,
                paused,
            },
        )
        .collect())
}

/// 当前有效档位的任务上限（按会员开关换算，和 `quota` 同口径）。
async fn task_limit(db: &mut SqliteConnection, tenant: TenantId, now: i64) -> Result<i64> {
    let limits = membership::effective_limits_in(db, tenant, now).await?;
    Ok(limits.tasks)
}

async fn current_end(
    conn: &mut SqliteConnection,
    tenant: TenantId,
    tier: Tier,
    now: i64,
) -> Result<Option<i64>> {
    if !matches!(tier, Tier::Starter | Tier::Plus | Tier::Pro | Tier::Max) {
        return Ok(None);
    }
    let end: Option<i64> = sqlx::query_scalar(
        "SELECT MAX(ends_at) FROM subscriptions WHERE tenant_id = ? AND tier = ? \
         AND status = 'active' AND starts_at <= ? AND ends_at > ?",
    )
    .bind(tenant.0)
    .bind(tier.as_str())
    .bind(now)
    .bind(now)
    .fetch_one(conn)
    .await?;
    Ok(end)
}

/// 保留名单：按排序（keep 优先、启用优先）取前 `limit` 个；不同设备的 local_id 可能相同，按任务主键计数。
fn kept_set(tasks: &[CloudTask], limit: i64) -> std::collections::HashSet<i64> {
    if limit < 0 {
        return Default::default();
    }
    tasks.iter().take(limit as usize).map(|t| t.id).collect()
}

/// 到期预览、提醒和实际降级共用同一角色判定。
async fn expiry_target(
    conn: &mut SqliteConnection,
    tenant: TenantId,
) -> Result<(Tier, crate::quota::Limits)> {
    let tier = membership::base_tier_in(conn, tenant).await?;
    let enabled = membership::enabled_in(conn).await?;
    Ok((
        tier,
        if tier == Tier::Free && crate::trial::enabled_in(conn).await? {
            crate::trial::free()
        } else {
            membership::limits_for(tier, enabled)
        },
    ))
}

async fn expiry_entitlements(
    conn: &mut SqliteConnection,
    tenant: TenantId,
    end: Option<i64>,
) -> Result<(Tier, crate::quota::Limits)> {
    if let Some(end) = end {
        // 当前段结束时可能已有下一段，预览应与届时实际执行的额度一致。
        return Ok((
            membership::effective_tier_in(conn, tenant, end).await?,
            membership::effective_limits_in(conn, tenant, end).await?,
        ));
    }
    expiry_target(conn, tenant).await
}

/// 到期影响评估：到期后按实际生效的额度核算受影响的任务数与账号数。
pub async fn expiry_impact(pool: &SqlitePool, tenant: TenantId, now: i64) -> Result<ExpiryImpact> {
    let mut conn = pool.acquire().await?;
    let tier = membership::effective_tier_in(&mut conn, tenant, now).await?;
    let end = current_end(&mut conn, tenant, tier, now).await?;
    let (target, limits) = expiry_entitlements(&mut conn, tenant, end).await?;
    let tasks = cloud_tasks(&mut conn, tenant).await?;
    let kept = kept_set(&tasks, limits.tasks);
    let affected_tasks = tasks.iter().filter(|t| !kept.contains(&t.id)).count() as i64;
    let accounts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM credentials WHERE tenant_id = ?")
        .bind(tenant.0)
        .fetch_one(&mut *conn)
        .await?;
    Ok(ExpiryImpact {
        tier: target.as_str().to_string(),
        tier_name: tier_name(target),
        limit_tasks: limits.tasks,
        limit_accounts: limits.credentials,
        limit_runs: limits.cloud_runs,
        cloud_tasks: tasks.len() as i64,
        affected_tasks,
        accounts,
        affected_accounts: (accounts - limits.credentials).max(0),
    })
}

/// 当前降级状态（只读，给会员中心与 API）。
pub async fn state(pool: &SqlitePool, tenant: TenantId, now: i64) -> Result<DowngradeState> {
    let tier = membership::effective_tier(pool, tenant, now).await?;
    let mut conn = pool.acquire().await?;
    let limit = task_limit(&mut conn, tenant, now).await?;
    let tasks = cloud_tasks(&mut conn, tenant).await?;
    // 到期后回落的档位与影响（到期前卡片与到期提醒同一口径）
    let period_end = current_end(&mut conn, tenant, tier, now).await?;
    let (exp_target, exp_limits) = expiry_entitlements(&mut conn, tenant, period_end).await?;
    let accounts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM credentials WHERE tenant_id = ?")
        .bind(tenant.0)
        .fetch_one(&mut *conn)
        .await?;
    drop(conn);
    let exp_kept = kept_set(&tasks, exp_limits.tasks);
    let expiry_will_pause = tasks.iter().filter(|t| !exp_kept.contains(&t.id)).count() as i64;
    let total = tasks.len() as i64;
    let kept = kept_set(&tasks, limit);
    let will_pause = tasks.iter().filter(|t| !kept.contains(&t.id)).count() as i64;
    let paused_now = tasks.iter().filter(|t| t.paused).count() as i64;
    let list: Vec<DowngradeTask> = tasks
        .into_iter()
        .map(|t| {
            let kept_now = kept.contains(&t.id);
            DowngradeTask {
                local_id: t.local_id,
                name: t.name,
                kind: t.kind,
                device_id: t.device_id,
                device_name: t.device_name,
                enabled: t.enabled,
                keep: t.keep,
                paused: t.paused,
                kept: kept_now,
            }
        })
        .collect();
    // 最近一次到期记录：仍处于到期后保留窗口（无有效付费订阅、到期 30 天内）
    let expired_at: Option<i64> =
        sqlx::query_scalar("SELECT NULLIF(expired_at, 0) FROM tenants WHERE id = ?")
            .bind(tenant.0)
            .fetch_optional(pool)
            .await?
            .flatten();
    let keep_until = if tier == Tier::Free && period_end.is_none() {
        expired_at.map(|e| e + KEEP_DAYS * 86_400)
    } else {
        None
    };
    Ok(DowngradeState {
        tier: tier.as_str().to_string(),
        tier_name: tier_name(tier),
        limit_tasks: limit,
        cloud_tasks: total,
        will_pause,
        paused_now,
        over_limit: total > limit,
        current_period_end: period_end,
        expired_at,
        keep_until,
        within_keep_window: keep_until.map(|k| now < k).unwrap_or(false),
        expiry_tier: exp_target.as_str().to_string(),
        expiry_tier_name: tier_name(exp_target),
        expiry_limit_tasks: exp_limits.tasks,
        expiry_limit_accounts: exp_limits.credentials,
        expiry_limit_runs: exp_limits.cloud_runs,
        expiry_will_pause,
        expiry_accounts: accounts,
        expiry_affected_accounts: (accounts - exp_limits.credentials).max(0),
        tasks: list,
    })
}

/// 对单个租户执行一次降级核对（幂等）：
/// - 额度足够（任务数 ≤ 上限）：解除全部暂停；
/// - 额度不足：保留名单（keep 优先、启用优先）之外的任务暂停，名单内的恢复；
///
/// 不删除任务、不改任务配置；返回本次新暂停的任务数。
struct ReconcileOutcome {
    limit: i64,
    total: i64,
    paused: Vec<String>,
    resumed: Vec<String>,
}

/// 事务内核对并落库暂停状态（快照写入与到期检查共用；调用方负责提交）。
async fn reconcile_in_tx(
    db: &mut SqliteConnection,
    tenant: TenantId,
    now: i64,
) -> Result<ReconcileOutcome> {
    let limit = task_limit(db, tenant, now).await?;
    let tasks = cloud_tasks(db, tenant).await?;
    let total = tasks.len() as i64;
    let kept = kept_set(&tasks, limit);
    let mut paused = Vec::new();
    let mut resumed = Vec::new();
    for t in &tasks {
        let should_pause = !kept.contains(&t.id);
        if should_pause && !t.paused {
            sqlx::query("UPDATE tasks SET paused = 1, paused_at = ? WHERE id = ?")
                .bind(now)
                .bind(t.id)
                .execute(&mut *db)
                .await?;
            paused.push(t.local_id.clone());
        } else if !should_pause && t.paused {
            sqlx::query("UPDATE tasks SET paused = 0, paused_at = 0, resume_after = ?, next_run_at = 0 WHERE id = ?")
                .bind(now)
                .bind(t.id)
                .execute(&mut *db)
                .await?;
            resumed.push(t.local_id.clone());
        }
    }
    // 被暂停任务的排队作业不再启动，并释放已占的额度预留（方案 §4.2）
    if !paused.is_empty() || !tasks.is_empty() {
        crate::usage::trim_paused_tasks(db, tenant, now).await?;
    }
    // 用户曾显式选择过保留项但额度变化后不在名单内：清掉 keep，避免下次恢复时误解
    for t in &tasks {
        if t.keep && !kept.contains(&t.id) {
            sqlx::query("UPDATE tasks SET keep = 0 WHERE id = ?")
                .bind(t.id)
                .execute(&mut *db)
                .await?;
        }
    }
    Ok(ReconcileOutcome {
        limit,
        total,
        paused,
        resumed,
    })
}

/// 写完任务镜像或撤销权益后，在同一事务内暂停超限任务并释放预留。
pub async fn reconcile_tasks_in(
    db: &mut SqliteConnection,
    tenant: TenantId,
    now: i64,
) -> Result<()> {
    let out = reconcile_in_tx(db, tenant, now).await?;
    if !out.paused.is_empty() {
        tracing::info!(
            "云端任务额度核对：tenant={} 上限 {} / 共 {}，暂停 {} 个",
            tenant.0,
            out.limit,
            out.total,
            out.paused.len()
        );
    }
    Ok(())
}

async fn apply_one(
    pool: &SqlitePool,
    tenant: TenantId,
    tier: Tier,
    now: i64,
    notify: bool,
) -> Result<u64> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    // 在写锁内复核，避免刚续费或已成为管理员的账号收到回落通知。
    let ends_at = if notify {
        if membership::effective_tier_in(&mut tx, tenant, now).await? != Tier::Free {
            return Ok(0);
        }
        let last: Option<(i64, String)> = sqlx::query_as(
            "SELECT ends_at, tier FROM subscriptions WHERE tenant_id = ? AND ends_at <= ? \
             AND status IN ('active','expired') AND tier IN ('starter','plus','pro','max') \
             AND starts_at < ends_at ORDER BY ends_at DESC, id DESC LIMIT 1",
        )
        .bind(tenant.0)
        .bind(now)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some((end, last_tier)) = last {
            sqlx::query("UPDATE tenants SET expired_at = ?, expired_tier = ? WHERE id = ?")
                .bind(end)
                .bind(last_tier)
                .bind(tenant.0)
                .execute(&mut *tx)
                .await?;
            end
        } else {
            0
        }
    } else {
        membership::queue_end(&mut tx, tenant, now)
            .await?
            .unwrap_or(0)
    };
    let out = reconcile_in_tx(&mut tx, tenant, now).await?;
    let action = if !out.paused.is_empty() || out.total > out.limit {
        "paused"
    } else if !out.resumed.is_empty() {
        "kept"
    } else {
        "none"
    };
    let paused_summary: String = out
        .paused
        .iter()
        .take(20)
        .cloned()
        .collect::<Vec<_>>()
        .join(",");
    sqlx::query(
        "INSERT INTO membership_downgrades (tenant_id, tier, ends_at, action, paused_ids, checked_at) \
         VALUES (?, ?, ?, ?, ?, ?) \
         ON CONFLICT(tenant_id, ends_at) DO UPDATE SET action = excluded.action, \
           paused_ids = excluded.paused_ids, checked_at = excluded.checked_at",
    )
    .bind(tenant.0)
    .bind(tier.as_str())
    .bind(ends_at)
    .bind(action)
    .bind(&paused_summary)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    if notify && out.total > out.limit {
        let over = out.total - out.limit;
        let title = format!("会员已到期，{over} 个云端任务已暂停");
        let next_step = if out.limit == 0 {
            "可在桌面端「云端中心」将任务切回本地执行，或续费恢复云端额度。"
        } else {
            "可在会员中心选择要保留的任务，或续费恢复云端额度。"
        };
        let body = format!(
            "当前 {} 的云端任务上限为 {} 个，你有 {} 个云端任务：超出的 {over} 个已暂停，\
             不会静默删除。{next_step}配置与凭据保留 30 天。",
            tier_name(tier),
            out.limit,
            out.total,
        );
        let _ = notices::create(
            pool,
            tenant.0,
            "expiry",
            &format!("downgrade:{}:{ends_at}:{}", tier.as_str(), out.total),
            &title,
            &body,
            now,
        )
        .await;
    }
    if !out.paused.is_empty() || !out.resumed.is_empty() {
        let _ = audit::record(
            pool,
            Some(tenant),
            "system:downgrade",
            "membership.downgrade",
            &format!(
                "上限 {}，暂停 {} 个，恢复 {} 个",
                out.limit,
                out.paused.len(),
                out.resumed.len()
            ),
        )
        .await;
    }
    Ok(out.paused.len() as u64)
}

/// 启动和后台巡检共用：两段订阅无缝衔接也会改变额度，但不应触发到期通知。
/// 只对可运行数量不符的租户加写锁；事务内重新取实时档位和任务保留顺序。
async fn reconcile_task_limits(pool: &SqlitePool, now: i64) -> Result<u64> {
    let counts: Vec<(i64, i64, i64)> = sqlx::query_as(
        "SELECT k.tenant_id, COUNT(*), SUM(k.paused = 0) FROM tasks k \
         JOIN tenants t ON t.id = k.tenant_id WHERE t.status = 'active' AND k.executor = 'cloud' \
         GROUP BY k.tenant_id",
    )
    .fetch_all(pool)
    .await?;
    if counts.is_empty() {
        return Ok(0);
    }
    let enabled = membership::enabled(pool).await?;
    let trials = crate::trial::enabled(pool).await?;
    let tiers = crate::membership_report::tenant_tiers(pool, now).await?;
    let trial_caps: std::collections::HashMap<i64, i64> = if trials {
        sqlx::query_as::<_, (i64, i64)>(
            "SELECT tenant_id, json_extract(terms,'$.tasks') FROM cloud_trials WHERE ends_at>?",
        )
        .bind(now)
        .fetch_all(pool)
        .await?
        .into_iter()
        .collect()
    } else {
        Default::default()
    };
    let mut changed = 0;
    for (id, total, active) in counts {
        let Some(&(tier, _)) = tiers.get(&id) else {
            continue;
        };
        let cap = if trials && tier == Tier::Free {
            *trial_caps.get(&id).unwrap_or(&0)
        } else {
            membership::limits_for(tier, enabled).tasks
        };
        if active != total.min(cap) {
            changed += reconcile_manual(pool, TenantId(id), now).await?.paused as u64;
        }
    }
    Ok(changed)
}

/// 在调度器启动前核对存量任务，设备离线时也不能依赖下一次快照。
pub async fn reconcile_legacy_tasks(pool: &SqlitePool, now: i64) -> Result<()> {
    reconcile_task_limits(pool, now).await?;
    Ok(())
}

/// 仅完全到期的普通账号记录保留窗口；其余档位变化单独按实际额度核对。
pub async fn sync_downgrades(pool: &SqlitePool, now: i64) -> Result<u64> {
    let rows: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT t.id FROM tenants t JOIN subscriptions s ON s.tenant_id = t.id \
         WHERE t.status = 'active' AND t.is_admin = 0 AND s.status IN ('active','expired') \
           AND s.tier IN ('starter','plus','pro','max') AND s.starts_at < s.ends_at \
           AND s.ends_at > t.expired_at AND s.ends_at <= ? \
           AND NOT EXISTS (SELECT 1 FROM subscriptions a WHERE a.tenant_id = t.id \
             AND a.status = 'active' AND a.tier IN ('starter','plus','pro','max') \
             AND a.starts_at <= ? AND a.ends_at > ?)",
    )
    .bind(now)
    .bind(now)
    .bind(now)
    .fetch_all(pool)
    .await?;
    let mut changed = 0;
    for id in rows {
        changed += apply_one(pool, TenantId(id), Tier::Free, now, true).await?;
    }
    Ok(changed + reconcile_task_limits(pool, now).await?)
}

/// 用户提交保留项：`keep_ids` 为要保留的云端任务 `local_id`。
/// 先写 keep 标记，再按「keep 优先、启用优先」重算暂停状态。
/// 返回（保留名单大小，本次新暂停数）。
pub async fn set_keep(
    pool: &SqlitePool,
    tenant: TenantId,
    keep_ids: &[String],
    now: i64,
) -> Result<(usize, usize)> {
    if keep_ids.len() > MAX_KEEP {
        anyhow::bail!("保留项最多 {MAX_KEEP} 个");
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let tasks = cloud_tasks(&mut tx, tenant).await?;
    let known: std::collections::HashSet<&str> =
        tasks.iter().map(|t| t.local_id.as_str()).collect();
    for id in keep_ids {
        if !known.contains(id.as_str()) {
            anyhow::bail!("保留项里有不存在的任务");
        }
    }
    for t in &tasks {
        let keep = keep_ids.iter().any(|k| k == &t.local_id);
        if keep != t.keep {
            sqlx::query("UPDATE tasks SET keep = ? WHERE id = ?")
                .bind(keep)
                .bind(t.id)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    let tier = membership::effective_tier(pool, tenant, now).await?;
    let paused = apply_one(pool, tenant, tier, now, false).await?;
    // 重算保留名单大小
    let mut conn = pool.acquire().await?;
    let limit = task_limit(&mut conn, tenant, now).await?;
    let after = cloud_tasks(&mut conn, tenant).await?;
    drop(conn);
    let kept = kept_set(&after, limit).len();
    let _ = audit::record(
        pool,
        Some(tenant),
        "user",
        "membership.downgrade.keep",
        &format!("选择保留 {} 个云端任务", keep_ids.len()),
    )
    .await;
    Ok((kept, paused as usize))
}

/// 租户续费/获赠恢复后调用：有效额度覆盖当前云端任务数时解除全部暂停（幂等）；
/// 仍不足时按保留顺序重新截断，返回本次解除暂停的数量。
pub async fn resume_if_covered(pool: &SqlitePool, tenant: TenantId, now: i64) -> Result<u64> {
    // 与到期降级核对共用同一事务内逻辑：额度足够时解除暂停，仍不足时按保留顺序重新截断
    // （新暂停任务的排队作业同步释放额度预留，保证与 `apply_one` 口径一致）
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let out = reconcile_in_tx(&mut tx, tenant, now).await?;
    tx.commit().await?;
    let resumed = out.resumed.len() as u64;
    if resumed > 0 {
        let _ = audit::record(
            pool,
            Some(tenant),
            "system:downgrade",
            "membership.downgrade.resume",
            &format!("续费/额度恢复，解除 {resumed} 个任务暂停"),
        )
        .await;
    }
    Ok(resumed)
}

/// 一次降级核对的摘要（管理员暂停/恢复后回传给运营端）。
#[derive(Debug, Clone, Copy, Default, serde::Serialize)]
pub struct ReconcileSummary {
    pub limit: i64,
    pub total: i64,
    pub paused: usize,
    pub resumed: usize,
}

/// 管理员暂停 / 恢复权益后立即按新档位核对任务暂停状态（幂等）。
/// 不发「已到期」通知：由调用方按暂停/恢复原因写站内通知与审计。
pub async fn reconcile_manual(
    pool: &SqlitePool,
    tenant: TenantId,
    now: i64,
) -> Result<ReconcileSummary> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let out = reconcile_in_tx(&mut tx, tenant, now).await?;
    tx.commit().await?;
    let summary = ReconcileSummary {
        limit: out.limit,
        total: out.total,
        paused: out.paused.len(),
        resumed: out.resumed.len(),
    };
    if !out.paused.is_empty() || !out.resumed.is_empty() {
        let _ = audit::record(
            pool,
            Some(tenant),
            "system:downgrade",
            "membership.downgrade",
            &format!(
                "上限 {}，暂停 {} 个，恢复 {} 个",
                out.limit,
                out.paused.len(),
                out.resumed.len()
            ),
        )
        .await;
    }
    Ok(summary)
}

/// 到期提醒用：到期后将受影响（超出回落档位上限）的任务数。
pub async fn affected_count(pool: &SqlitePool, tenant: TenantId, now: i64) -> Result<i64> {
    Ok(expiry_impact(pool, tenant, now).await?.affected_tasks)
}

/// 到期时间文案（通知用）。
pub fn fmt_end(ts: i64) -> String {
    bjtime::fmt_short(ts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;

    async fn setup() -> (tempfile::TempDir, SqlitePool, TenantId) {
        let dir = tempfile::tempdir().unwrap();
        let pool = db::connect(&dir.path().join("d.db")).await.unwrap();
        let id = crate::auth::create_tenant(&pool, "d@example.com", "password-123", false)
            .await
            .unwrap();
        sqlx::query("INSERT INTO devices (id, tenant_id, name, token_hash, created_at) VALUES (1, ?, 'pc', 'x', 0)")
            .bind(id.0)
            .execute(&pool)
            .await
            .unwrap();
        crate::settings::set(&pool, membership::ENABLED, "1")
            .await
            .unwrap();
        (dir, pool, id)
    }

    async fn add_task(pool: &SqlitePool, tenant: TenantId, n: i64, enabled: bool) {
        for i in 0..n {
            sqlx::query(
                "INSERT INTO tasks (tenant_id, device_id, local_id, kind, name, executor, enabled, schedule_json, created_at, updated_at) \
                 VALUES (?, 1, ?, 'zepp-step', ?, 'cloud', ?, '{}', 0, 0)",
            )
            .bind(tenant.0)
            .bind(format!("t{i}"))
            .bind(format!("任务{i}"))
            .bind(enabled)
            .execute(pool)
            .await
            .unwrap();
        }
    }

    #[tokio::test]
    async fn over_limit_tasks_are_paused_and_notified() {
        let (_d, pool, tenant) = setup().await;
        add_task(&pool, tenant, 3, true).await;
        let now = chrono::Utc::now().timestamp();
        let st = state(&pool, tenant, now).await.unwrap();
        assert_eq!(st.limit_tasks, 1);
        assert_eq!(st.cloud_tasks, 3);
        assert_eq!(st.will_pause, 2);
        assert!(st.over_limit);
        apply_one(&pool, tenant, Tier::Free, now, true)
            .await
            .unwrap();
        let paused: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM tasks WHERE tenant_id=? AND paused=1")
                .bind(tenant.0)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(paused, 2);
        let st = state(&pool, tenant, now).await.unwrap();
        assert_eq!(st.paused_now, 2);
        let n: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM user_notices WHERE tenant_id=? AND kind='expiry' AND title LIKE '%已暂停%'",
        )
        .bind(tenant.0)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 1);
    }

    #[tokio::test]
    async fn keep_selection_restores_chosen_and_pauses_rest() {
        let (_d, pool, tenant) = setup().await;
        add_task(&pool, tenant, 3, true).await;
        let now = chrono::Utc::now().timestamp();
        apply_one(&pool, tenant, Tier::Free, now, false)
            .await
            .unwrap();
        set_keep(&pool, tenant, &["t2".to_string()], now)
            .await
            .unwrap();
        let rows: Vec<(String, i64, i64)> = sqlx::query_as(
            "SELECT local_id, keep, paused FROM tasks WHERE tenant_id=? ORDER BY local_id",
        )
        .bind(tenant.0)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            rows,
            vec![
                ("t0".into(), 0, 1),
                ("t1".into(), 0, 1),
                ("t2".into(), 1, 0)
            ]
        );
    }

    #[tokio::test]
    async fn resume_if_covered_clears_pauses_after_upgrade() {
        let (_d, pool, tenant) = setup().await;
        add_task(&pool, tenant, 3, true).await;
        let now = chrono::Utc::now().timestamp();
        apply_one(&pool, tenant, Tier::Free, now, false)
            .await
            .unwrap();
        let mut tx = pool.begin().await.unwrap();
        crate::billing::grant_subscription(
            &mut tx,
            crate::billing::GrantSpec {
                tenant_id: tenant.0,
                tier: Tier::Plus,
                source: "grant",
                source_ref: "test-plus",
                base: 0,
                days: 30,
                months: 0,
                now,
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let n = resume_if_covered(&pool, tenant, now).await.unwrap();
        assert_eq!(n, 2);
        let paused: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM tasks WHERE tenant_id=? AND paused=1")
                .bind(tenant.0)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(paused, 0);
    }
}
