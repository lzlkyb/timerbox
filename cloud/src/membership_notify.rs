//! 会员相关站内通知的文案与写入（方案 §3.8 / §9.3）。
//!
//! 所有写入都是幂等的：每条通知带稳定 `dedup`（订单号 / 批次 / 到期时间），
//! 重复结算、重跑批次或服务重启不会刷出重复消息。

use anyhow::Result;
use sqlx::SqlitePool;

use crate::billing;
use crate::bjtime;
use crate::membership::Tier;
use crate::notices;

/// 时长文案：「1 个月」「3 个月」「7 天」。
pub fn duration_label(months: i64, days: i64) -> String {
    if months > 0 {
        format!("{months} 个月")
    } else {
        format!("{days} 天")
    }
}

fn tier_label(tier: Tier) -> String {
    format!("{}（{}）", tier.display_name(), tier.subtitle())
}

/// 购买到账通知。`order_no` 对应的订单必须已处于 paid 状态。
pub async fn order_paid(pool: &SqlitePool, order_no: &str) -> Result<()> {
    let row: Option<(i64, String, i64)> =
        sqlx::query_as("SELECT tenant_id, tier, months FROM billing_orders WHERE order_no = ?")
            .bind(order_no)
            .fetch_optional(pool)
            .await?;
    let Some((tenant_id, tier_s, months)) = row else {
        return Ok(());
    };
    let tier = Tier::from_plan(&tier_s).unwrap_or(Tier::Free);
    let end: Option<i64> = sqlx::query_scalar(
        "SELECT ends_at FROM subscriptions WHERE tenant_id = ? AND source = 'purchase' AND source_ref = ?",
    )
    .bind(tenant_id)
    .bind(order_no)
    .fetch_optional(pool)
    .await?;
    let body = match end {
        Some(end) => format!(
            "订单 {order_no}，{}，有效期至 {}。到期不自动续费。",
            duration_label(months, 0),
            bjtime::fmt_short(end)
        ),
        None => format!(
            "订单 {order_no}，{}，权益已到账。到期不自动续费。",
            duration_label(months, 0)
        ),
    };
    let title = format!("{} 已开通", tier_label(tier));
    notices::create(
        pool,
        tenant_id,
        "membership",
        &format!("order:{order_no}"),
        &title,
        &body,
        chrono::Utc::now().timestamp(),
    )
    .await?;
    // 到期前 7 天内续费的回馈 15 天（方案 §3.4）：单独一条通知，dedup 按订单幂等
    let bonus_end: Option<i64> = sqlx::query_scalar(
        "SELECT ends_at FROM subscriptions WHERE tenant_id = ? AND source = 'renewal' AND source_ref = ?",
    )
    .bind(tenant_id)
    .bind(format!("renewal:{order_no}"))
    .fetch_optional(pool)
    .await?;
    if let Some(bonus_end) = bonus_end {
        notices::create(
            pool,
            tenant_id,
            "membership",
            &format!("renewal:{order_no}"),
            "续费回馈：已赠送 15 天",
            &format!(
                "到期前 7 天内续费，额外赠送 {} 天 {}，有效期顺延至 {}。",
                billing::RENEWAL_BONUS_DAYS,
                tier_label(tier),
                bjtime::fmt_short(bonus_end)
            ),
            chrono::Utc::now().timestamp(),
        )
        .await?;
    }
    Ok(())
}

/// 赠送到账通知。`kind`：`launch`（老用户首发）/ `register`（新用户注册）。
#[allow(clippy::too_many_arguments)]
pub async fn gift(
    pool: &SqlitePool,
    tenant_id: i64,
    kind: &str,
    tier: Tier,
    months: i64,
    days: i64,
    end: i64,
    now: i64,
) -> Result<()> {
    let when = bjtime::fmt_short(end);
    let (title, body) = match kind {
        "register" => (
            format!("已赠送 {}", tier_label(tier)),
            format!("新用户注册福利：有效期至 {when}，到期后按 Free 执行，不自动扣款。"),
        ),
        _ => (
            format!("已为你开通 {}", tier_label(tier)),
            format!(
                "上线首发福利：免费版从 10 个云端托管任务收紧为 1 个，老用户自动获赠 {} 作为过渡。\
                 有效期至 {when}，到期后按 Free 执行，不自动扣款。",
                duration_label(months, days)
            ),
        ),
    };
    // 注册赠送一户一次；首发批次按到期时间区分（续期/补偿后再赠送会得到新的到期时间）
    let dedup = if kind == "register" {
        format!("gift:register:{tenant_id}")
    } else {
        format!("gift:launch:{tenant_id}:{end}")
    };
    notices::create(pool, tenant_id, "membership", &dedup, &title, &body, now).await?;
    Ok(())
}

/// 兑换码到账通知。
pub async fn code_redeemed(
    pool: &SqlitePool,
    tenant_id: i64,
    tier: Tier,
    months: i64,
    days: i64,
    end: i64,
    now: i64,
) -> Result<()> {
    notices::create(
        pool,
        tenant_id,
        "membership",
        &format!("code:{tenant_id}:{end}:{tier}", tier = tier.as_str()),
        &format!("兑换码已到账：{} {}", tier.display_name(), tier.subtitle()),
        &format!(
            "增加 {}，新的到期时间 {}。",
            duration_label(months, days),
            bjtime::fmt_short(end)
        ),
        now,
    )
    .await?;
    Ok(())
}

/// 到期前提醒（7 / 3 / 1 天）与到期回落通知。后台循环每 30 秒调用一次，按 dedup 幂等。
///
/// 返回本次新写入的条数。
pub async fn sync_expiry(pool: &SqlitePool, now: i64) -> Result<u64> {
    let mut created = 0_u64;
    // 当前有效订阅（每个租户取最晚到期的一条）：7 天内到期发提醒
    let ending: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT s.tenant_id, s.tier, MAX(s.ends_at) AS ends_at \
         FROM subscriptions s JOIN tenants t ON t.id = s.tenant_id \
         WHERE s.status = 'active' AND s.ends_at > ? AND s.ends_at <= ? AND t.status = 'active' \
           AND t.is_admin = 0 AND s.tier IN ('starter','plus','pro','max') AND s.starts_at < s.ends_at \
         GROUP BY s.tenant_id, s.tier",
    )
    .bind(now)
    .bind(now + 7 * 86_400)
    .fetch_all(pool)
    .await?;
    for (tenant_id, tier_s, ends_at) in ending {
        let tier = Tier::from_plan(&tier_s).unwrap_or(Tier::Free);
        if tier == Tier::Free {
            continue;
        }
        // 有更晚到期的有效订阅说明当前不是到期点（队列里还有后续权益）
        let later = current_end(pool, tenant_id, now).await?;
        if later.unwrap_or(0) > ends_at {
            continue;
        }
        // 不到 1 天、1–3 天、3–7 天三档；按剩余秒数取档，不出现「约 0 天后到期」
        let left_secs = ends_at - now;
        let bucket = if left_secs <= 86_400 {
            1
        } else if left_secs <= 3 * 86_400 {
            3
        } else {
            7
        };
        let title = if bucket == 1 {
            format!("{} 会员不到 1 天后到期", tier.display_name())
        } else {
            format!("{} 会员约 {bucket} 天后到期", tier.display_name())
        };
        // 到期后受影响的任务与账号（按回落档位核算，与会员中心到期前卡片同一口径）。
        // 查不到影响范围时宁可不发这一条（30 秒后会重试），也不能发一条「0 个任务 / 0 个账号」的假通知。
        let impact = match crate::membership_downgrade::expiry_impact(
            pool,
            crate::models::TenantId(tenant_id),
            now,
        )
        .await
        {
            Ok(impact) => impact,
            Err(e) => {
                tracing::warn!("到期提醒核算受影响范围失败 tid={tenant_id}: {e:#}");
                continue;
            }
        };
        let mut body = format!(
            "到期时间 {}。到期后回落到 {}：{} 个云端任务 / {} 个账号 / 每日 {} 次执行。",
            bjtime::fmt_short(ends_at),
            if impact.tier_name.is_empty() {
                "Free（免费版）".to_string()
            } else {
                impact.tier_name.clone()
            },
            impact.limit_tasks,
            impact.limit_accounts,
            impact.limit_runs,
        );
        if impact.affected_tasks > 0 && impact.limit_tasks == 0 {
            body.push_str(&format!(
                "你当前的 {} 个云端任务到期后都会暂停，可在桌面端切回本地继续执行。",
                impact.cloud_tasks
            ));
        } else if impact.affected_tasks > 0 {
            body.push_str(&format!(
                "你当前有 {} 个云端任务，到期后将超出上限 {} 个，超出的任务会暂停并由你选择保留项（不静默删除）；",
                impact.cloud_tasks, impact.affected_tasks
            ));
        } else if impact.cloud_tasks > 0 {
            body.push_str(&format!(
                "你当前有 {} 个云端任务，在额度内，到期不受影响；",
                impact.cloud_tasks
            ));
        }
        if impact.affected_accounts > 0 {
            body.push_str(&format!(
                "当前有 {} 个云端账号，超出上限 {} 个（超额账号不会删除，但到期后不能新增账号）；",
                impact.accounts, impact.affected_accounts
            ));
        } else if impact.accounts > 0 {
            body.push_str(&format!("当前 {} 个云端账号在额度内；", impact.accounts));
        }
        body.push_str("续费可保持现有额度，到期不自动扣款。");
        let n: i64 = sqlx::query_scalar(
            "INSERT INTO user_notices (tenant_id, kind, dedup, title, body, created_at) \
             VALUES (?, 'expiry', ?, ?, ?, ?) \
             ON CONFLICT(tenant_id, dedup) WHERE dedup <> '' DO NOTHING RETURNING id",
        )
        .bind(tenant_id)
        .bind(format!("expiry:{tier_s}:{ends_at}:{bucket}"))
        .bind(&title)
        .bind(&body)
        .bind(now)
        .fetch_optional(pool)
        .await?
        .unwrap_or(0);
        if n > 0 {
            created += 1;
        }
    }
    // 刚过期（24 小时内）且没有后续有效订阅的租户：发「已到期回落 Free」通知
    let expired: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT s.tenant_id, s.tier, MAX(s.ends_at) AS ends_at \
         FROM subscriptions s JOIN tenants t ON t.id = s.tenant_id \
         WHERE s.status = 'active' AND s.ends_at <= ? AND s.ends_at > ? AND t.status = 'active' \
           AND t.is_admin = 0 AND s.tier IN ('starter','plus','pro','max') AND s.starts_at < s.ends_at \
         GROUP BY s.tenant_id, s.tier",
    )
    .bind(now)
    .bind(now - 86_400)
    .fetch_all(pool)
    .await?;
    for (tenant_id, tier_s, ends_at) in expired {
        let tier = Tier::from_plan(&tier_s).unwrap_or(Tier::Free);
        if tier == Tier::Free {
            continue;
        }
        let later = current_end(pool, tenant_id, now).await?;
        if later.is_some() {
            continue;
        }
        let limits = crate::membership::effective_limits_in(
            &mut *pool.acquire().await?,
            crate::models::TenantId(tenant_id),
            now,
        )
        .await?;
        let body = if limits.tasks == 0 {
            "你的会员已到期，云端任务将暂停。配置与凭据保留 30 天，可续费恢复，或在桌面端切回本地。到期未自动扣款。"
        } else {
            "你的会员已到期，云端任务按当前额度执行。配置与凭据保留 30 天，续费可恢复会员额度。到期未自动扣款。"
        };
        let n: i64 = sqlx::query_scalar(
            "INSERT INTO user_notices (tenant_id, kind, dedup, title, body, created_at) \
             VALUES (?, 'expiry', ?, ?, ?, ?) \
             ON CONFLICT(tenant_id, dedup) WHERE dedup <> '' DO NOTHING RETURNING id",
        )
        .bind(tenant_id)
        .bind(format!("expired:{tier_s}:{ends_at}"))
        .bind(format!("{} 已到期，已回落到 Free", tier.display_name()))
        .bind(body)
        .bind(now)
        .fetch_optional(pool)
        .await?
        .unwrap_or(0);
        if n > 0 {
            created += 1;
        }
    }
    Ok(created)
}

/// 给订单结算用：读订单并产出通知（`billing::process_transaction` 调用）。
/// 与 [`order_paid`] 同义，保留独立入口便于测试直接注入。
pub async fn order_paid_for(pool: &SqlitePool, order_no: &str) -> Result<()> {
    order_paid(pool, order_no).await
}

/// 测试/运维辅助：某租户权益的当前到期时间（没有有效订阅返回 None）。
pub async fn current_end(pool: &SqlitePool, tenant_id: i64, now: i64) -> Result<Option<i64>> {
    let mut conn = pool.acquire().await?;
    crate::membership::queue_end(&mut conn, crate::models::TenantId(tenant_id), now).await
}
