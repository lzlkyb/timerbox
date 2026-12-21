//! 管理端会员运营报表：商业概览、订单 / 待认领流水 / 兑换码列表。
//!
//! 只读聚合，给 `admin::overview` 与 `/api/app/admin/membership/*` 查询接口用。
//! 金额一律整数分；统计区间按北京时间近 30 天。

use anyhow::Result;
use serde_json::{Value, json};
use sqlx::SqlitePool;

use crate::membership::{self, Tier};

/// 免费到付费转化（口径见各字段注释；窗口 = 近 `window_days` 天）。
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct ConversionStats {
    /// 分母：窗口起点（`now - window_days`）已存在且当时无有效订阅的免费档普通账号数
    pub free_base: i64,
    /// 分子：上述账号中在窗口内完成首次付费（此前从无已支付订单）的人数
    pub paid_users: i64,
    /// 百分比（保留 2 位）；分母为 0 时为 null
    pub rate_pct: Option<f64>,
}

/// 到期续费（口径见各字段注释；窗口 = 近 `window_days` 天）。
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct RenewalStats {
    /// 分母：窗口内有有效订阅到期（`ends_at ∈ [from, now]`）的普通账号数
    pub expired_users: i64,
    /// 分子：其中在到期之后（`paid_at > ends_at`）再次付费的人数
    pub renewed_users: i64,
    /// 到期后未再付费（流失）= 分母 - 分子
    pub churned_users: i64,
    /// 百分比（保留 2 位）；分母为 0 时为 null
    pub rate_pct: Option<f64>,
    /// 按北京时间自然日拆分的到期/续费/流失（仅列出有到期的日期）
    pub trend: Vec<RenewalDay>,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct RenewalDay {
    pub day: String,
    pub expired: i64,
    pub renewed: i64,
    pub churned: i64,
}

/// 容量与成本（方案 §10）。库内没有计费数据的项明确标「未采集」，不写 0。
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct CapacityStats {
    pub runs_today: i64,
    pub runs_7d: i64,
    pub queued_jobs: i64,
    pub due_jobs: i64,
    pub oldest_due_seconds: i64,
    /// 近 7 天已结束作业从 `run_at` 到 `updated_at` 的平均/最大秒数（近似延迟；表无 started_at）
    pub job_latency_avg_secs: Option<f64>,
    pub job_latency_max_secs: Option<i64>,
    pub finished_jobs_7d: i64,
    pub retry_jobs_7d: i64,
    /// 重试率 = 近 7 天 attempts > 1 的已结束作业数 / 已结束作业数
    pub retry_rate_pct: Option<f64>,
    /// 套餐使用率 = 有效付费普通租户云端任务占用总和 / 对应档位任务上限总和 × 100
    pub plan_utilization_pct: Option<f64>,
    pub paid_tenants_with_limit: i64,
    /// 站点饱和度 = 今日最忙站点 runs 数 / 该站点日限额 × 100（仅统计 site_limits 配置了 >0 日限额的站点）
    pub site_saturation_pct: Option<f64>,
    pub busiest_site: Option<String>,
    /// 成本项：库内无计费数据
    pub storage_cost: String,
    pub compute_cost: String,
    /// 明确未采集的指标清单
    pub uncollected: Vec<String>,
}

fn rate_pct(num: i64, den: i64) -> Option<f64> {
    if den <= 0 {
        None
    } else {
        Some(((num as f64) * 10_000.0 / (den as f64)).round() / 100.0)
    }
}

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
    /// 免费到付费转化
    pub conversion: ConversionStats,
    /// 到期续费与流失
    pub renewal: RenewalStats,
    /// 容量与成本
    pub capacity: CapacityStats,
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

    // ---------- 转化：窗口内首次付费普通用户 / 窗口初免费普通用户 ----------
    let conversion = {
        let (free_base,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM tenants t \
             WHERE t.is_admin = 0 AND t.status = 'active' AND t.plan = 'free' AND t.created_at <= ? \
               AND NOT EXISTS (SELECT 1 FROM subscriptions s WHERE s.tenant_id = t.id \
                 AND s.status = 'active' AND s.starts_at <= ? AND s.ends_at > ?)",
        )
        .bind(from)
        .bind(from)
        .bind(from)
        .fetch_one(pool)
        .await?;
        let (paid_users,): (i64,) = sqlx::query_as(
            "SELECT COUNT(DISTINCT o.tenant_id) FROM billing_orders o JOIN tenants t ON t.id = o.tenant_id \
             WHERE t.is_admin = 0 AND t.status = 'active' AND t.plan = 'free' AND t.created_at <= ? \
               AND NOT EXISTS (SELECT 1 FROM subscriptions s WHERE s.tenant_id = t.id \
                 AND s.status = 'active' AND s.starts_at <= ? AND s.ends_at > ?) \
               AND o.status IN ('paid','refunded') AND o.paid_at IS NOT NULL \
               AND o.paid_at >= ? AND o.paid_at <= ? \
               AND NOT EXISTS (SELECT 1 FROM billing_orders p WHERE p.tenant_id = o.tenant_id \
                 AND p.status IN ('paid','refunded') AND p.paid_at IS NOT NULL AND p.paid_at < ?)",
        )
        .bind(from)
        .bind(from)
        .bind(from)
        .bind(from)
        .bind(now)
        .bind(from)
        .fetch_one(pool)
        .await?;
        ConversionStats {
            free_base,
            paid_users,
            rate_pct: rate_pct(paid_users, free_base),
        }
    };

    // ---------- 续费与流失：窗口内到期后再次付费 / 窗口内到期 ----------
    let renewal = {
        let expires: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT s.tenant_id, MAX(s.ends_at) FROM subscriptions s JOIN tenants t ON t.id = s.tenant_id \
             WHERE t.is_admin = 0 AND t.status = 'active' AND s.status IN ('active','expired') \
               AND s.ends_at >= ? AND s.ends_at <= ? GROUP BY s.tenant_id ORDER BY s.tenant_id",
        )
        .bind(from)
        .bind(now)
        .fetch_all(pool)
        .await?;
        let paid: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT o.tenant_id, o.paid_at FROM billing_orders o JOIN tenants t ON t.id = o.tenant_id \
             WHERE t.is_admin = 0 AND o.status IN ('paid','refunded') AND o.paid_at IS NOT NULL \
               AND o.paid_at > ? AND o.paid_at <= ?",
        )
        .bind(from)
        .bind(now)
        .fetch_all(pool)
        .await?;
        let mut paid_by_tenant: std::collections::HashMap<i64, Vec<i64>> =
            std::collections::HashMap::new();
        for (tid, paid_at) in paid {
            paid_by_tenant.entry(tid).or_default().push(paid_at);
        }
        let mut trend: std::collections::BTreeMap<String, (i64, i64)> =
            std::collections::BTreeMap::new();
        let mut expired_users = 0_i64;
        let mut renewed_users = 0_i64;
        for (tid, ends_at) in &expires {
            expired_users += 1;
            let renewed = paid_by_tenant
                .get(tid)
                .is_some_and(|v| v.iter().any(|paid_at| *paid_at > *ends_at));
            if renewed {
                renewed_users += 1;
            }
            let day = crate::bjtime::date_of(*ends_at)
                .map(|d| d.format("%Y-%m-%d").to_string())
                .unwrap_or_default();
            let row = trend.entry(day).or_insert((0, 0));
            row.0 += 1;
            if renewed {
                row.1 += 1;
            }
        }
        let trend: Vec<RenewalDay> = trend
            .into_iter()
            .map(|(day, (expired, renewed))| RenewalDay {
                day,
                expired,
                renewed,
                churned: expired - renewed,
            })
            .collect();
        RenewalStats {
            expired_users,
            renewed_users,
            churned_users: expired_users - renewed_users,
            rate_pct: rate_pct(renewed_users, expired_users),
            trend,
        }
    };

    // ---------- 容量与成本 ----------
    let capacity = {
        let day_start = crate::bjtime::day_start_ts(crate::bjtime::today());
        let week_ago = now - 7 * 86_400;
        let (runs_today,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM runs WHERE created_at >= ?")
                .bind(day_start)
                .fetch_one(pool)
                .await?;
        let (runs_7d,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM runs WHERE created_at >= ?")
            .bind(week_ago)
            .fetch_one(pool)
            .await?;
        let (queued_jobs,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM cloud_jobs WHERE status = 'queued'")
                .fetch_one(pool)
                .await?;
        let (due_jobs,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM cloud_jobs WHERE status = 'queued' AND run_at <= ?",
        )
        .bind(now)
        .fetch_one(pool)
        .await?;
        let oldest_run_at: Option<i64> = sqlx::query_scalar(
            "SELECT MIN(run_at) FROM cloud_jobs WHERE status = 'queued' AND run_at <= ?",
        )
        .bind(now)
        .fetch_one(pool)
        .await?;
        let oldest_due_seconds = oldest_run_at.map(|t| (now - t).max(0)).unwrap_or(0);
        let (latency_avg, latency_max, finished_jobs_7d): (Option<f64>, Option<i64>, i64) =
            sqlx::query_as(
                "SELECT AVG(updated_at - run_at), MAX(updated_at - run_at), COUNT(*) FROM cloud_jobs \
                 WHERE status IN ('done','failed','needs_auth','uncertain') \
                   AND updated_at >= ? AND updated_at >= run_at",
            )
            .bind(week_ago)
            .fetch_one(pool)
            .await?;
        let (retry_jobs_7d,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM cloud_jobs \
             WHERE status IN ('done','failed','needs_auth','uncertain') AND updated_at >= ? AND attempts > 1",
        )
        .bind(week_ago)
        .fetch_one(pool)
        .await?;
        let task_rows: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT tenant_id, COUNT(*) FROM tasks WHERE executor = 'cloud' GROUP BY tenant_id",
        )
        .fetch_all(pool)
        .await?;
        let task_map: std::collections::HashMap<i64, i64> = task_rows.into_iter().collect();
        let enabled = membership::enabled(pool).await.unwrap_or(false);
        let mut used_sum = 0_i64;
        let mut limit_sum = 0_i64;
        let mut paid_tenants_with_limit = 0_i64;
        for (tid, (tier, _)) in &eff {
            if admin_ids.contains(tid) {
                continue;
            }
            if tier.rank() < Tier::Starter.rank()
                || matches!(tier, Tier::LegacyPro | Tier::LegacyInvite)
            {
                continue;
            }
            let limit = membership::limits_for(*tier, enabled).tasks.max(0);
            limit_sum += limit;
            used_sum += task_map.get(tid).copied().unwrap_or(0);
            paid_tenants_with_limit += 1;
        }
        let plan_utilization_pct = if limit_sum > 0 {
            Some(((used_sum as f64) * 10_000.0 / (limit_sum as f64)).round() / 100.0)
        } else {
            None
        };
        let sites: Vec<(String, i64)> =
            sqlx::query_as("SELECT site, daily_cap FROM site_limits WHERE daily_cap > 0")
                .fetch_all(pool)
                .await?;
        let site_runs: Vec<(String, i64)> = sqlx::query_as(
            "SELECT site, COUNT(*) FROM runs \
             WHERE created_at >= ? AND site IS NOT NULL AND site != '' GROUP BY site",
        )
        .bind(day_start)
        .fetch_all(pool)
        .await?;
        let run_map: std::collections::HashMap<String, i64> = site_runs.into_iter().collect();
        let mut busiest: Option<(String, f64)> = None;
        for (site, cap) in sites {
            let used = run_map.get(&site).copied().unwrap_or(0);
            let pct_val = used as f64 * 100.0 / cap as f64;
            if busiest.as_ref().map(|(_, b)| pct_val > *b).unwrap_or(true) {
                busiest = Some((site, pct_val));
            }
        }
        let (busiest_site, site_saturation_pct) = match busiest {
            Some((site, p)) => (Some(site), Some((p * 100.0).round() / 100.0)),
            None => (None, None),
        };
        CapacityStats {
            runs_today,
            runs_7d,
            queued_jobs,
            due_jobs,
            oldest_due_seconds,
            job_latency_avg_secs: latency_avg.map(|v| (v * 100.0).round() / 100.0),
            job_latency_max_secs: latency_max,
            finished_jobs_7d,
            retry_jobs_7d,
            retry_rate_pct: rate_pct(retry_jobs_7d, finished_jobs_7d),
            plan_utilization_pct,
            paid_tenants_with_limit,
            site_saturation_pct,
            busiest_site,
            storage_cost: "未采集".into(),
            compute_cost: "未采集".into(),
            uncollected: vec!["存储成本".into(), "执行成本".into(), "带宽成本".into()],
        }
    };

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
        conversion,
        renewal,
        capacity,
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
        paid_cents: i64,
        topup_cents: i64,
        topup_expires_at: Option<i64>,
        overpay_cents: i64,
        claim_count: i64,
        partial_deadline: Option<i64>,
        closed_at: Option<i64>,
        close_reason: String,
    }
    let trimmed = query.trim().to_lowercase();
    let q = format!("%{trimmed}%");
    let rows = sqlx::query_as::<_, Row>(
        "SELECT o.order_no, o.tenant_id, t.email, o.tier, o.months, o.list_price_cents, o.pay_cents, \
                o.price_kind, o.price_version, o.status, o.pay_trade_no, o.created_at, o.paid_at, \
                o.paid_cents, o.topup_cents, o.topup_expires_at, o.overpay_cents, o.claim_count, \
                o.partial_deadline, o.closed_at, o.close_reason \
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
                "paid_cents": o.paid_cents,
                "topup_cents": o.topup_cents,
                "topup_expires_at": o.topup_expires_at,
                "overpay_cents": o.overpay_cents,
                "claim_count": o.claim_count,
                "partial_deadline": o.partial_deadline,
                "closed_at": o.closed_at,
                "close_reason": o.close_reason,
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
        resolved_by: String,
        suggested_order_no: String,
    }
    let rows = sqlx::query_as::<_, Row>(
        "SELECT id, trade_no, amount_cents, trans_dt, other_account, type_tag, reason, status, \
                linked_order_no, note, created_at, resolved_by, suggested_order_no \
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
                "resolved_by": r.resolved_by,
                "suggested_order_no": r.suggested_order_no,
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
        batch_id: i64,
        allowed_tenant_id: Option<i64>,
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
        "SELECT substr(code_hash, 1, 12) AS id, batch, batch_id, allowed_tenant_id, tier, days, months, \
                expires_at, status, note, created_at, used_at, used_by \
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
                "batch_id": r.batch_id,
                "allowed_tenant_id": r.allowed_tenant_id,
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

#[derive(sqlx::FromRow)]
struct CodeBatchRow {
    id: i64,
    batch_key: String,
    tier: String,
    days: i64,
    months: i64,
    total_count: i64,
    expires_at: i64,
    note: String,
    allowed_tenant_id: Option<i64>,
    allowed_email: String,
    per_user_limit: i64,
    user_days_cap: i64,
    status: String,
    disabled_at: i64,
    disabled_by: String,
    disabled_note: String,
    created_by: String,
    created_at: i64,
    used: i64,
    unused: i64,
    disabled_codes: i64,
}

fn batch_json(b: &CodeBatchRow) -> Value {
    let tier = Tier::from_plan(&b.tier).unwrap_or(Tier::Free);
    json!({
        "id": b.id,
        "batch_key": b.batch_key,
        "tier": b.tier,
        "tier_name": tier.display_name(),
        "days": b.days,
        "months": b.months,
        "total_count": b.total_count,
        "expires_at": b.expires_at,
        "note": b.note,
        "allowed_tenant_id": b.allowed_tenant_id,
        "allowed_email": b.allowed_email,
        "per_user_limit": b.per_user_limit,
        "user_days_cap": b.user_days_cap,
        "status": b.status,
        "disabled_at": b.disabled_at,
        "disabled_by": b.disabled_by,
        "disabled_note": b.disabled_note,
        "created_by": b.created_by,
        "created_at": b.created_at,
        "used": b.used,
        "unused": b.unused,
        "disabled_codes": b.disabled_codes,
    })
}

const BATCH_SELECT: &str = "\
SELECT b.id, b.batch_key, b.tier, b.days, b.months, b.total_count, b.expires_at, b.note, \
       b.allowed_tenant_id, b.allowed_email, b.per_user_limit, b.user_days_cap, b.status, \
       b.disabled_at, b.disabled_by, b.disabled_note, b.created_by, b.created_at, \
       COALESCE(SUM(CASE WHEN c.status = 'used' THEN 1 ELSE 0 END), 0) AS used, \
       COALESCE(SUM(CASE WHEN c.status = 'unused' THEN 1 ELSE 0 END), 0) AS unused, \
       COALESCE(SUM(CASE WHEN c.status = 'disabled' THEN 1 ELSE 0 END), 0) AS disabled_codes \
FROM membership_code_batches b LEFT JOIN membership_codes c ON c.batch_id = b.id";

/// 兑换码批次列表（方案 §3.13）：含备注、指定用户、次数/天数上限与使用统计，不含原码。
pub async fn code_batches_list(pool: &SqlitePool, limit: i64) -> Result<Value> {
    let sql = format!("{BATCH_SELECT} GROUP BY b.id ORDER BY b.created_at DESC, b.id DESC LIMIT ?");
    let rows: Vec<CodeBatchRow> = sqlx::query_as(&sql)
        .bind(limit.clamp(1, 200))
        .fetch_all(pool)
        .await?;
    let batches: Vec<Value> = rows.iter().map(batch_json).collect();
    Ok(json!({ "batches": batches }))
}

/// 单个批次的兑换情况与用户记录（不含原码）。
pub async fn code_batch_detail(pool: &SqlitePool, batch_id: i64) -> Result<Option<Value>> {
    let sql = format!("{BATCH_SELECT} WHERE b.id = ? GROUP BY b.id");
    let row: Option<CodeBatchRow> = sqlx::query_as(&sql)
        .bind(batch_id)
        .fetch_optional(pool)
        .await?;
    let Some(batch) = row else {
        return Ok(None);
    };
    #[derive(sqlx::FromRow)]
    struct CodeMini {
        id: String,
        tier: String,
        days: i64,
        months: i64,
        expires_at: i64,
        status: String,
        used_at: Option<i64>,
        used_by: Option<i64>,
    }
    let codes: Vec<CodeMini> = sqlx::query_as(
        "SELECT substr(code_hash, 1, 12) AS id, tier, days, months, expires_at, status, used_at, used_by \
         FROM membership_codes WHERE batch_id = ? ORDER BY id",
    )
    .bind(batch_id)
    .fetch_all(pool)
    .await?;
    let code_list: Vec<Value> = codes
        .into_iter()
        .map(|c| {
            json!({
                "id": c.id,
                "tier": c.tier,
                "days": c.days,
                "months": c.months,
                "expires_at": c.expires_at,
                "status": c.status,
                "used_at": c.used_at,
                "used_by": c.used_by,
            })
        })
        .collect();
    #[derive(sqlx::FromRow)]
    struct RedemptionRow {
        code_id: String,
        tenant_id: i64,
        email: String,
        days: i64,
        natural_days: i64,
        created_at: i64,
    }
    let redemptions: Vec<RedemptionRow> = sqlx::query_as(
        "SELECT substr(c.code_hash, 1, 12) AS code_id, r.tenant_id, t.email, r.days, r.natural_days, r.created_at \
         FROM membership_code_redemptions r \
         JOIN membership_codes c ON c.id = r.code_id \
         JOIN tenants t ON t.id = r.tenant_id \
         WHERE c.batch_id = ? ORDER BY r.created_at DESC, r.id DESC",
    )
    .bind(batch_id)
    .fetch_all(pool)
    .await?;
    let records: Vec<Value> = redemptions
        .into_iter()
        .map(|r| {
            json!({
                "code_id": r.code_id,
                "tenant_id": r.tenant_id,
                "email": r.email,
                "days": r.days,
                "natural_days": r.natural_days,
                "redeemed_at": r.created_at,
            })
        })
        .collect();
    Ok(Some(json!({
        "batch": batch_json(&batch),
        "codes": code_list,
        "redemptions": records,
    })))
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
