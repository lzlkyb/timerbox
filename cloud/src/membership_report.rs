//! 管理端会员运营报表：商业概览、订单 / 待认领流水 / 兑换码列表。
//!
//! 只读聚合，给 `admin::overview` 与 `/api/app/admin/membership/*` 查询接口用。
//! 金额一律整数分；统计区间按北京时间近 30 天。

use anyhow::Result;
use serde_json::{Value, json};
use sqlx::SqlitePool;

use crate::membership::Tier;

/// 商业概览（方案 §10）：只统计真实发生的订单与退款，不把未支付订单算进收入。
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct BusinessStats {
    /// 有效付费会员数（普通账号里有效档位高于 Free 的，不含管理员；历史档单列）
    pub active_paid: i64,
    /// 历史档租户数（legacy_pro / legacy_invite）
    pub legacy: i64,
    /// 近 30 天有新支付成功的用户数（按租户去重，含之后退款的）
    pub new_paid_30d: i64,
    /// 近 30 天实收（分）：期间内已支付且未退款的订单实付合计
    pub paid_30d_cents: i64,
    /// 近 30 天退款（分）
    pub refunds_30d_cents: i64,
    /// 近 30 天退款笔数
    pub refunds_30d: i64,
    /// 近 7 天内到期的有效订阅租户数
    pub expiring_7d: i64,
    /// 待认领流水笔数
    pub unmatched_pending: i64,
    /// 有效订阅覆盖到的租户数
    pub paid_subs: i64,
    /// 有效档位分布
    pub plan_counts: Vec<PlanCount>,
    /// 统计区间（天）
    pub window_days: i64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PlanCount {
    pub tier: String,
    pub count: i64,
}

/// 有效档位与到期时间（`None` = 没有有效订阅）。
pub type TenantTierMap = std::collections::HashMap<i64, (Tier, Option<i64>)>;

fn best_effective(tenants: &[(i64, String)], subs: &[(i64, String, i64)]) -> TenantTierMap {
    let mut best: std::collections::HashMap<i64, (Tier, i64)> = std::collections::HashMap::new();
    for (tid, tier, ends) in subs {
        let t = Tier::from_plan(tier).unwrap_or(Tier::Free);
        best.entry(*tid)
            .and_modify(|(cur, end)| {
                if t.rank() > cur.rank() {
                    *cur = t;
                }
                if *ends > *end {
                    *end = *ends;
                }
            })
            .or_insert((t, *ends));
    }
    let mut out = TenantTierMap::new();
    for (id, plan) in tenants {
        let base = Tier::from_plan(plan).unwrap_or(Tier::Free);
        let (sub_tier, sub_end) = best.get(id).copied().unwrap_or((Tier::Free, 0));
        let tier = if sub_tier.rank() > base.rank() {
            sub_tier
        } else {
            base
        };
        out.insert(*id, (tier, if sub_end > 0 { Some(sub_end) } else { None }));
    }
    out
}

/// 每个租户的有效档位与到期时间（管理端租户列表用）。
pub async fn tenant_tiers(pool: &SqlitePool, now: i64) -> Result<TenantTierMap> {
    let tenants: Vec<(i64, String)> = sqlx::query_as("SELECT id, plan FROM tenants")
        .fetch_all(pool)
        .await?;
    let subs: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT tenant_id, tier, ends_at FROM subscriptions \
         WHERE status = 'active' AND starts_at <= ? AND ends_at > ?",
    )
    .bind(now)
    .bind(now)
    .fetch_all(pool)
    .await?;
    Ok(best_effective(&tenants, &subs))
}

/// 商业概览。`now` 为当前 Unix 秒。
pub async fn business_stats(pool: &SqlitePool, now: i64) -> Result<BusinessStats> {
    let from = now - 30 * 86_400;
    let tenants: Vec<(i64, String, bool)> = sqlx::query_as(
        "SELECT id, plan, is_admin FROM tenants WHERE status = 'active' ORDER BY id",
    )
    .fetch_all(pool)
    .await?;
    let plain: Vec<(i64, String)> = tenants.iter().map(|(id, p, _)| (*id, p.clone())).collect();
    let subs: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT tenant_id, tier, ends_at FROM subscriptions \
         WHERE status = 'active' AND starts_at <= ? AND ends_at > ?",
    )
    .bind(now)
    .bind(now)
    .fetch_all(pool)
    .await?;
    let eff = best_effective(&plain, &subs);
    let admin_ids: std::collections::HashSet<i64> = tenants
        .iter()
        .filter(|(_, _, a)| *a)
        .map(|(id, _, _)| *id)
        .collect();
    let mut counts: std::collections::BTreeMap<&'static str, i64> =
        std::collections::BTreeMap::new();
    let mut active_paid = 0_i64;
    let mut legacy = 0_i64;
    let mut expiring_7d = 0_i64;
    let mut paid_subs = 0_i64;
    for (id, (tier, period_end)) in &eff {
        *counts.entry(tier.as_str()).or_insert(0) += 1;
        if matches!(tier, Tier::LegacyPro | Tier::LegacyInvite) {
            legacy += 1;
        } else if tier.rank() >= Tier::Starter.rank() && !admin_ids.contains(id) {
            active_paid += 1;
        }
        if let Some(end) = period_end {
            paid_subs += 1;
            if *end <= now + 7 * 86_400 {
                expiring_7d += 1;
            }
        }
    }
    let plan_counts: Vec<PlanCount> = counts
        .into_iter()
        .map(|(tier, count)| PlanCount {
            tier: tier.to_string(),
            count,
        })
        .collect();

    let (new_paid_30d,): (i64,) = sqlx::query_as(
        "SELECT COUNT(DISTINCT tenant_id) FROM billing_orders \
         WHERE paid_at IS NOT NULL AND paid_at >= ? AND status IN ('paid','refunded')",
    )
    .bind(from)
    .fetch_one(pool)
    .await?;
    let (paid_30d_cents,): (i64,) = sqlx::query_as(
        "SELECT COALESCE(SUM(pay_cents), 0) FROM billing_orders \
         WHERE paid_at IS NOT NULL AND paid_at >= ? AND status = 'paid'",
    )
    .bind(from)
    .fetch_one(pool)
    .await?;
    let (refunds_30d, refunds_30d_cents): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*), COALESCE(SUM(amount_cents), 0) FROM billing_refunds WHERE created_at >= ?",
    )
    .bind(from)
    .fetch_one(pool)
    .await?;
    let (unmatched_pending,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM billing_unmatched_transactions WHERE status = 'pending'",
    )
    .fetch_one(pool)
    .await?;
    Ok(BusinessStats {
        active_paid,
        legacy,
        new_paid_30d,
        paid_30d_cents,
        refunds_30d_cents,
        refunds_30d,
        expiring_7d,
        unmatched_pending,
        paid_subs,
        plan_counts,
        window_days: 30,
    })
}

/// 管理端最近订单（可按订单号 / 邮箱片段 / 状态过滤），最多 `limit` 条。
pub async fn recent_orders(pool: &SqlitePool, query: &str, limit: i64) -> Result<Vec<Value>> {
    #[derive(sqlx::FromRow)]
    struct Row {
        order_no: String,
        tenant_id: i64,
        email: String,
        tier: String,
        months: i64,
        list_price_cents: i64,
        pay_cents: i64,
        price_kind: String,
        price_version: String,
        status: String,
        pay_trade_no: String,
        created_at: i64,
        paid_at: Option<i64>,
    }
    let trimmed = query.trim().to_lowercase();
    let q = format!("%{trimmed}%");
    let rows = sqlx::query_as::<_, Row>(
        "SELECT o.order_no, o.tenant_id, t.email, o.tier, o.months, o.list_price_cents, o.pay_cents, \
                o.price_kind, o.price_version, o.status, o.pay_trade_no, o.created_at, o.paid_at \
         FROM billing_orders o JOIN tenants t ON t.id = o.tenant_id \
         WHERE ? = '' OR lower(o.order_no) LIKE ? OR lower(t.email) LIKE ? OR o.status LIKE ? \
         ORDER BY o.created_at DESC LIMIT ?",
    )
    .bind(&trimmed)
    .bind(&q)
    .bind(&q)
    .bind(&q)
    .bind(limit.clamp(1, 200))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|o| {
            let tier = Tier::from_plan(&o.tier).unwrap_or(Tier::Free);
            json!({
                "order_no": o.order_no,
                "tenant_id": o.tenant_id,
                "email": o.email,
                "tier": o.tier,
                "tier_name": tier.display_name(),
                "tier_subtitle": tier.subtitle(),
                "months": o.months,
                "list_price_cents": o.list_price_cents,
                "pay_cents": o.pay_cents,
                "price_kind": o.price_kind,
                "price_version": o.price_version,
                "status": o.status,
                "pay_trade_no": o.pay_trade_no,
                "created_at": o.created_at,
                "paid_at": o.paid_at,
            })
        })
        .collect())
}

/// 待认领流水（待处理的排前面）。
pub async fn unmatched_list(pool: &SqlitePool, limit: i64) -> Result<Vec<Value>> {
    #[derive(sqlx::FromRow)]
    struct Row {
        id: i64,
        trade_no: String,
        amount_cents: i64,
        trans_dt: String,
        other_account: String,
        type_tag: String,
        reason: String,
        status: String,
        linked_order_no: Option<String>,
        note: String,
        created_at: i64,
    }
    let rows = sqlx::query_as::<_, Row>(
        "SELECT id, trade_no, amount_cents, trans_dt, other_account, type_tag, reason, status, \
                linked_order_no, note, created_at \
         FROM billing_unmatched_transactions \
         ORDER BY CASE status WHEN 'pending' THEN 0 ELSE 1 END, created_at DESC LIMIT ?",
    )
    .bind(limit.clamp(1, 200))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.id,
                "trade_no": r.trade_no,
                "amount_cents": r.amount_cents,
                "trans_dt": r.trans_dt,
                "other_account": r.other_account,
                "type_tag": r.type_tag,
                "reason": r.reason,
                "status": r.status,
                "linked_order_no": r.linked_order_no,
                "note": r.note,
                "created_at": r.created_at,
            })
        })
        .collect())
}

/// 兑换码列表（不返回原码，也不返回完整摘要；`id` 是摘要前 12 位，用于停用）。
pub async fn codes_list(pool: &SqlitePool, limit: i64) -> Result<Value> {
    #[derive(sqlx::FromRow)]
    struct CodeRow {
        id: String,
        batch: String,
        tier: String,
        days: i64,
        months: i64,
        expires_at: i64,
        status: String,
        note: String,
        created_at: i64,
        used_at: Option<i64>,
        used_by: Option<i64>,
    }
    let rows = sqlx::query_as::<_, CodeRow>(
        "SELECT substr(code_hash, 1, 12) AS id, batch, tier, days, months, expires_at, status, note, \
                    created_at, used_at, used_by \
             FROM membership_codes ORDER BY created_at DESC, id DESC LIMIT ?",
    )
    .bind(limit.clamp(1, 500))
    .fetch_all(pool)
    .await?;
    let mut unused = 0_i64;
    let mut used = 0_i64;
    let mut disabled = 0_i64;
    let list: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            match r.status.as_str() {
                "used" => used += 1,
                "disabled" => disabled += 1,
                _ => unused += 1,
            }
            json!({
                "id": r.id,
                "batch": r.batch,
                "tier": r.tier,
                "days": r.days,
                "months": r.months,
                "expires_at": r.expires_at,
                "status": r.status,
                "note": r.note,
                "created_at": r.created_at,
                "used_at": r.used_at,
                "used_by": r.used_by,
            })
        })
        .collect();
    Ok(json!({
        "codes": list,
        "summary": {"unused": unused, "used": used, "disabled": disabled},
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_counts_serialize_as_array() {
        let s = BusinessStats {
            plan_counts: vec![PlanCount {
                tier: "plus".into(),
                count: 2,
            }],
            ..Default::default()
        };
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["plan_counts"][0]["tier"], "plus");
        assert_eq!(v["plan_counts"][0]["count"], 2);
    }
}
