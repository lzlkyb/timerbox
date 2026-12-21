//! 独立日终对账（方案 §6.4 / P3-2）：每天核对前一个自然日，检查是否存在漏匹配流水与未结算订单。
//!
//! - 失败可重试：查账失败记录 `status = 'failed'` 并累计 `attempts`，`run_if_due` 每次 tick 重试；
//! - 漏天可补跑：从昨日往前直到遇到已完成/跳过的日期，缺失或失败的日期按顺序补跑（最多 31 天）；
//! - 匹配走 `billing::process_transaction`（按到账时间 7 天回溯），所以日终能真正补结算前一日漏单；
//! - 结果写入 `billing_daily_closes`（按日主键幂等），有异常写告警与审计。

use anyhow::Result;
use serde::Serialize;
use sqlx::SqlitePool;

use crate::audit;
use crate::billing::{self, AlipayConfig, MatchOutcome};
use crate::quota;

/// 日终对账在零点后多久才执行（给前一日最后一笔流水与查账落库留时间）。
pub const GRACE_SECS: i64 = 300;
/// 最多自动补跑/重试多少天。
pub const MAX_BACKFILL_DAYS: usize = 31;

/// 一条日终核对记录。
#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct DailyClose {
    pub day: String,
    pub checked_at: i64,
    pub fetched: i64,
    pub paid: i64,
    pub unmatched: i64,
    pub pending_orders: i64,
    pub unsettled_paid: i64,
    pub open_unmatched: i64,
    pub alipay_checked: bool,
    /// 异常摘要（换行分隔），空串表示无异常。
    pub alerts: String,
    pub attempts: i64,
    /// done | failed | skipped
    pub status: String,
    pub created_at: i64,
}

const CLOSE_COLUMNS: &str = "day, checked_at, fetched, paid, unmatched, pending_orders, \
     unsettled_paid, open_unmatched, alipay_checked, alerts, attempts, status, created_at";

/// 「前一日」窗口 `[start, end)` 与对应的北京时间日期。
pub async fn previous_day_window(pool: &SqlitePool, now: i64) -> Result<(String, i64, i64)> {
    let tz = crate::usage::timezone(pool).await?;
    let (today_start, _) = quota::day_window(&tz, now);
    let (prev_start, prev_end) = quota::day_window(&tz, today_start - 1);
    let day = chrono::DateTime::from_timestamp(prev_start, 0)
        .and_then(|dt| {
            tz.parse::<chrono_tz::Tz>()
                .ok()
                .map(|z| dt.with_timezone(&z))
        })
        .map(|dt| dt.date_naive().to_string())
        .unwrap_or_default();
    Ok((day, prev_start, prev_end))
}

/// 需求调度：过了零点宽限期后，从昨日往前收集所有待重试（failed）或缺失的日期并顺序补跑；
/// 遇到已完成/跳过的日期即停止（连续历史基线）。返回最后写入的一条记录。
pub async fn run_if_due(
    pool: &SqlitePool,
    cfg: Option<&AlipayConfig>,
    now: i64,
) -> Result<Option<DailyClose>> {
    let (day, _start, end) = previous_day_window(pool, now).await?;
    if day.is_empty() || now < end + GRACE_SECS {
        return Ok(None);
    }
    let mut pending: Vec<(String, i64, i64)> = Vec::new();
    let mut cursor = now;
    for _ in 0..MAX_BACKFILL_DAYS {
        let (d, s, e) = previous_day_window(pool, cursor).await?;
        if d.is_empty() {
            break;
        }
        let row: Option<(String, i64)> =
            sqlx::query_as("SELECT status, alipay_checked FROM billing_daily_closes WHERE day = ?")
                .bind(&d)
                .fetch_optional(pool)
                .await?;
        match row {
            Some((status, checked)) if checked != 0 || status == "skipped" => break,
            Some(_) => pending.push((d, s, e)),
            None => {
                let older: i64 =
                    sqlx::query_scalar("SELECT COUNT(*) FROM billing_daily_closes WHERE day < ?")
                        .bind(&d)
                        .fetch_one(pool)
                        .await?;
                pending.push((d, s, e));
                // 没有更早的记录说明已到历史起点，不再往前补
                if older == 0 {
                    break;
                }
            }
        }
        cursor = s - 1;
    }
    pending.reverse();
    let mut last = None;
    for (d, s, e) in pending {
        last = Some(run_for_day(pool, cfg, &d, s, e, now).await?);
    }
    Ok(last)
}

/// 对指定日 `[start, end)` 执行一次日终对账并记录结果；已成功或跳过的日期直接返回原记录。
pub async fn run_for_day(
    pool: &SqlitePool,
    cfg: Option<&AlipayConfig>,
    day: &str,
    start: i64,
    end: i64,
    now: i64,
) -> Result<DailyClose> {
    let existing: Option<DailyClose> = sqlx::query_as(&format!(
        "SELECT {CLOSE_COLUMNS} FROM billing_daily_closes WHERE day = ?"
    ))
    .bind(day)
    .fetch_optional(pool)
    .await?;
    if let Some(row) = &existing
        && (row.alipay_checked || row.status == "skipped")
    {
        return Ok(row.clone());
    }
    let attempts = existing.as_ref().map(|r| r.attempts).unwrap_or(0) + 1;

    let mut fetched = 0_i64;
    let mut paid = 0_i64;
    let mut unmatched = 0_i64;
    let mut alipay_checked = false;
    let mut status = "done";
    let mut alerts: Vec<String> = Vec::new();

    // 1. 对前一日完整查账一次（不依赖是否有 pending 订单）
    match cfg {
        Some(cfg) => {
            let http = reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(20))
                .build()?;
            let (start_s, end_s) = billing::format_dt(start, end);
            match billing::fetch_account_log(cfg, &http, &start_s, &end_s).await {
                Ok((txns, _total)) => {
                    alipay_checked = true;
                    fetched = txns.len() as i64;
                    for txn in &txns {
                        match billing::process_transaction(pool, txn, now).await? {
                            MatchOutcome::Paid(_) => paid += 1,
                            MatchOutcome::Unmatched(_) => unmatched += 1,
                            MatchOutcome::Duplicate | MatchOutcome::Ignored => {}
                        }
                    }
                }
                Err(e) => {
                    status = "failed";
                    alerts.push(format!("支付宝日终查账失败（第 {attempts} 次）：{e}"));
                }
            }
        }
        None => {
            status = "skipped";
            alerts.push("未配置支付宝查账参数，仅完成数据库侧核对".to_string());
        }
    }

    // 2. 前一日之前创建、到今天仍未关闭的待支付订单
    let (pending_orders,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM billing_orders WHERE status = 'pending' AND created_at < ?",
    )
    .bind(end)
    .fetch_one(pool)
    .await?;
    if pending_orders > 0 {
        alerts.push(format!(
            "{pending_orders} 笔 {day} 及以前创建的订单仍未关闭（待支付或过期未清理）"
        ));
    }

    // 2b. 前一日及以前创建、仍处于部分付款（partial）或关闭待退款的订单
    let (partial_orders,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM billing_orders \
         WHERE status IN ('partial','closed_refund_due') AND created_at < ?",
    )
    .bind(end)
    .fetch_one(pool)
    .await?;
    if partial_orders > 0 {
        alerts.push(format!(
            "{partial_orders} 笔 {day} 及以前创建的订单仍为部分付款/待退款，请核对补差或退款任务"
        ));
    }

    // 3. 已支付但没有对应购买订阅的订单（结算事务原子完成，出现即为异常）
    let (unsettled_paid,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM billing_orders o \
         WHERE o.status = 'paid' AND o.created_at < ? \
           AND NOT EXISTS (SELECT 1 FROM subscriptions s \
                           WHERE s.tenant_id = o.tenant_id AND s.source = 'purchase' AND s.source_ref = o.order_no)",
    )
    .bind(end)
    .fetch_one(pool)
    .await?;
    if unsettled_paid > 0 {
        alerts.push(format!(
            "{unsettled_paid} 笔已支付订单没有对应权益订阅，请人工核对"
        ));
    }

    // 4. 前一日及以前产生、仍待处理的待认领流水
    let (open_unmatched,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM billing_unmatched_transactions WHERE status = 'pending' AND created_at < ?",
    )
    .bind(end)
    .fetch_one(pool)
    .await?;
    if open_unmatched > 0 {
        alerts.push(format!(
            "{open_unmatched} 笔 {day} 及以前的待认领流水尚未处理"
        ));
    }

    let alert_text = alerts.join("\n");
    sqlx::query(
        "INSERT INTO billing_daily_closes \
         (day, checked_at, fetched, paid, unmatched, pending_orders, unsettled_paid, open_unmatched, \
          alipay_checked, alerts, attempts, status, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(day) DO UPDATE SET \
           checked_at = excluded.checked_at, fetched = excluded.fetched, paid = excluded.paid, \
           unmatched = excluded.unmatched, pending_orders = excluded.pending_orders, \
           unsettled_paid = excluded.unsettled_paid, open_unmatched = excluded.open_unmatched, \
           alipay_checked = excluded.alipay_checked, alerts = excluded.alerts, \
           attempts = excluded.attempts, status = excluded.status",
    )
    .bind(day)
    .bind(now)
    .bind(fetched)
    .bind(paid)
    .bind(unmatched)
    .bind(pending_orders)
    .bind(unsettled_paid)
    .bind(open_unmatched)
    .bind(alipay_checked)
    .bind(&alert_text)
    .bind(attempts)
    .bind(status)
    .bind(now)
    .execute(pool)
    .await?;

    if status == "failed" {
        tracing::warn!(day, attempts, "日终对账失败，将自动重试: {alert_text}");
    } else if !alerts.is_empty() {
        tracing::warn!(day, %alert_text, "日终对账发现异常");
    } else {
        tracing::info!(day, fetched, paid, "日终对账完成，无异常");
    }
    if !alerts.is_empty() {
        let _ = audit::record(
            pool,
            None,
            "system:daily_close",
            "billing.daily_close",
            &format!("{day}（{status}）：{}", alerts.join("；")),
        )
        .await;
    }

    Ok(DailyClose {
        day: day.to_string(),
        checked_at: now,
        fetched,
        paid,
        unmatched,
        pending_orders,
        unsettled_paid,
        open_unmatched,
        alipay_checked,
        alerts: alert_text,
        attempts,
        status: status.to_string(),
        created_at: existing.map(|r| r.created_at).unwrap_or(now),
    })
}

/// 最近若干天的日终对账记录（新到旧）。
pub async fn recent(pool: &SqlitePool, limit: i64) -> Result<Vec<DailyClose>> {
    let rows = sqlx::query_as::<_, DailyClose>(&format!(
        "SELECT {CLOSE_COLUMNS} FROM billing_daily_closes ORDER BY day DESC LIMIT ?"
    ))
    .bind(limit.clamp(1, 90))
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::models::TenantId;

    async fn setup() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().unwrap();
        let pool = db::connect(&dir.path().join("close.db")).await.unwrap();
        (dir, pool)
    }

    #[tokio::test]
    async fn daily_close_records_anomalies_and_is_idempotent() {
        let (_d, pool) = setup().await;
        let tenant: i64 = sqlx::query_scalar(
            "INSERT INTO tenants (email, password_hash, plan, created_at) VALUES ('a@example.com','x','free',0) RETURNING id",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        // 昨日窗口：2026-12-19 00:00:00 UTC 起到次日
        let start = 1_797_638_400_i64;
        let end = start + 86_400;
        let now = end + 600;
        sqlx::query(
            "INSERT INTO billing_orders (order_no, tenant_id, tier, months, channel, list_price_cents, pay_cents, price_kind, first_purchase, status, idem_key, created_at, expires_at) \
             VALUES ('TBPENDING', ?, 'plus', 1, 'alipay_bill', 690, 690, 'regular', 0, 'pending', 'k1', ?, ?)",
        )
        .bind(tenant)
        .bind(start + 100)
        .bind(start + 100 + 900)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO billing_orders (order_no, tenant_id, tier, months, channel, list_price_cents, pay_cents, price_kind, first_purchase, status, idem_key, created_at, expires_at) \
             VALUES ('TBPAID', ?, 'plus', 1, 'alipay_bill', 690, 690, 'regular', 0, 'paid', 'k2', ?, ?)",
        )
        .bind(tenant)
        .bind(start + 200)
        .bind(start + 200 + 900)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO billing_unmatched_transactions (channel, trade_no, amount_cents, trans_dt, reason, status, created_at, updated_at) \
             VALUES ('alipay_bill', 'TXN1', 690, '2026-12-19 08:00:00', 'amount_mismatch', 'pending', ?, ?)",
        )
        .bind(start + 300)
        .bind(start + 300)
        .execute(&pool)
        .await
        .unwrap();

        let close = run_for_day(&pool, None, "2026-12-19", start, end, now)
            .await
            .unwrap();
        assert!(!close.alipay_checked);
        assert_eq!(close.status, "skipped");
        assert_eq!(close.pending_orders, 1);
        assert_eq!(close.unsettled_paid, 1);
        assert_eq!(close.open_unmatched, 1);
        assert!(
            close.alerts.contains("未配置支付宝查账参数"),
            "{}",
            close.alerts
        );
        assert!(close.alerts.contains("待认领流水"), "{}", close.alerts);
        assert!(
            close.alerts.contains("没有对应权益订阅"),
            "{}",
            close.alerts
        );

        let rows = recent(&pool, 10).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].day, "2026-12-19");

        // 已记录过的日期直接返回原记录，不重复写
        let again = run_for_day(&pool, None, "2026-12-19", start, end, now + 60)
            .await
            .unwrap();
        assert_eq!(again.alerts, close.alerts);
        assert_eq!(again.checked_at, close.checked_at);
        assert_eq!(recent(&pool, 10).await.unwrap().len(), 1);

        // 未到零点宽限期不跑
        let due: Option<DailyClose> = run_if_due(&pool, None, end + 60).await.unwrap();
        assert!(due.is_none());
        let _ = TenantId(tenant);
    }
}
