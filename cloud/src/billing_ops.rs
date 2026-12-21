//! 支付运营兜底与自动化（P3）：部分付款生命周期、退款任务、认领撤销、运营任务队列。
//!
//! - `sync_partial_lifecycle`：部分付款到期自动关闭（保留认领绑定，不释放为无主待认领）并生成
//!   待退款任务；到期前 24 小时发送补差提醒；
//! - `close_partial_order` / `revoke_claim_order`：管理员关闭/撤销，统一走同一套退款任务；
//! - `complete_refund_task`：管理员线下转账后登记完成；
//! - `sync_tasks` / `list_tasks` / `complete_task`：把待认领、部分付款、待退款、日终失败
//!   统一排队、去重、超时告警；
//! - `metrics`：管理端观测指标。

use anyhow::{Result, bail};
use serde::Serialize;
use sqlx::{SqliteConnection, SqlitePool};

use crate::audit;
use crate::billing::{self, ORDER_COLUMNS, Order};
use crate::models::TenantId;

fn refund_no() -> String {
    format!("RF{}", crate::auth::random_token(8).to_uppercase())
}

/// 登记一条待处理退款任务（线下打款前状态 `pending`，避免重复建单）。
#[allow(clippy::too_many_arguments)]
pub(crate) async fn create_refund_task(
    tx: &mut SqliteConnection,
    order: &Order,
    amount_cents: i64,
    source: &str,
    trade_no: &str,
    operator: &str,
    note: &str,
    now: i64,
) -> Result<String> {
    if amount_cents <= 0 {
        bail!("退款金额必须大于 0");
    }
    let existing: Option<String> = sqlx::query_scalar(
        "SELECT refund_no FROM billing_refunds \
         WHERE order_no = ? AND source = ? AND status = 'pending' AND trade_no = ? LIMIT 1",
    )
    .bind(&order.order_no)
    .bind(source)
    .bind(trade_no)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(no) = existing {
        return Ok(no);
    }
    let no = refund_no();
    sqlx::query(
        "INSERT INTO billing_refunds \
         (refund_no, order_no, tenant_id, amount_cents, channel_refund_no, status, note, operator, \
          created_at, source, trade_no, updated_at) \
         VALUES (?, ?, ?, ?, '', 'pending', ?, ?, ?, ?, ?, ?)",
    )
    .bind(&no)
    .bind(&order.order_no)
    .bind(order.tenant_id)
    .bind(amount_cents)
    .bind(note)
    .bind(operator)
    .bind(now)
    .bind(source)
    .bind(trade_no)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    Ok(no)
}

/// 把部分付款订单关闭为 `closed_refund_due`：保留认领绑定与支付明细，不释放为无主待认领；
/// 生成待退款任务（金额 = 已认领实付），回退首购资格。
async fn close_partial_tx(
    tx: &mut SqliteConnection,
    order: &Order,
    operator: &str,
    note: &str,
    now: i64,
) -> Result<String> {
    let changed = sqlx::query(
        "UPDATE billing_orders SET status = 'closed_refund_due', topup_cents = 0, \
         topup_issued_at = NULL, topup_expires_at = NULL, closed_at = ?, close_reason = 'partial_closed', \
         first_purchase = CASE WHEN price_kind = 'first' THEN 0 ELSE first_purchase END \
         WHERE order_no = ? AND status = 'partial'",
    )
    .bind(now)
    .bind(&order.order_no)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if changed != 1 {
        bail!("订单状态已变更，关闭失败");
    }
    let refund_no = create_refund_task(
        tx,
        order,
        order.paid_cents,
        "partial_closed",
        "",
        operator,
        &format!("部分付款订单 {} 关闭，退已认领金额：{note}", order.order_no),
        now,
    )
    .await?;
    Ok(refund_no)
}

/// 管理员关闭部分付款订单：转入待退款任务，保留认领绑定。
pub async fn close_partial_order(
    pool: &SqlitePool,
    operator: &str,
    order_no: &str,
    note: &str,
    now: i64,
) -> Result<()> {
    if note.trim().is_empty() {
        bail!("关闭部分付款订单必须填写原因");
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let order = crate::billing_claims::load_order_admin(&mut tx, order_no).await?;
    if order.status != "partial" {
        bail!("只有部分付款（partial）订单可以关闭");
    }
    let refund_no = close_partial_tx(&mut tx, &order, operator, note.trim(), now).await?;
    tx.commit().await?;
    audit::record(
        pool,
        Some(TenantId(order.tenant_id)),
        operator,
        "billing.claim.close",
        &format!(
            "关闭部分付款订单 {order_no}，生成待退款任务 {refund_no}（{} 分）：{note}",
            order.paid_cents
        ),
    )
    .await?;
    let _ = crate::notices::create(
        pool,
        order.tenant_id,
        "billing",
        &format!("partial-closed:{order_no}"),
        "部分付款订单已关闭，退款待处理",
        &format!(
            "订单 {order_no} 的部分付款 {} 元已转入退款处理（退款单 {refund_no}），\
             款项将通过线下转账退回，请留意到账。",
            crate::membership_ops::format_cents(order.paid_cents)
        ),
        now,
    )
    .await;
    Ok(())
}

/// 后台部分付款生命周期（P3-4）：到期自动关闭进入退款任务；到期前 24 小时提醒补差。
/// 返回本次自动关闭的订单数。
pub async fn sync_partial_lifecycle(pool: &SqlitePool, now: i64) -> Result<usize> {
    let overdue: Vec<String> = sqlx::query_scalar(
        "SELECT order_no FROM billing_orders \
         WHERE status = 'partial' \
           AND COALESCE(partial_deadline, created_at + ?) <= ?",
    )
    .bind(billing::PARTIAL_CLOSE_SECS)
    .bind(now)
    .fetch_all(pool)
    .await?;
    let mut closed = 0;
    for order_no in overdue {
        let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
        let order = match crate::billing_claims::load_order_admin(&mut tx, &order_no).await {
            Ok(o) => o,
            Err(_) => continue,
        };
        if order.status != "partial" {
            continue;
        }
        let refund_no = close_partial_tx(
            &mut tx,
            &order,
            "system:auto_partial",
            "超过补差截止时间自动关闭",
            now,
        )
        .await?;
        tx.commit().await?;
        closed += 1;
        audit::record(
            pool,
            Some(TenantId(order.tenant_id)),
            "system:auto_partial",
            "billing.claim.partial_timeout",
            &format!(
                "部分付款订单 {order_no} 超时自动关闭，生成待退款任务 {refund_no}（{} 分）",
                order.paid_cents
            ),
        )
        .await?;
        let _ = crate::notices::create(
            pool,
            order.tenant_id,
            "billing",
            &format!("partial-closed:{order_no}"),
            "部分付款订单已超时关闭，退款待处理",
            &format!(
                "订单 {order_no} 超过 {} 小时未完成补差，已自动关闭；已认领的 {} 元将按线下转账退回（退款单 {refund_no}）。",
                billing::PARTIAL_CLOSE_SECS / 3600,
                crate::membership_ops::format_cents(order.paid_cents)
            ),
            now,
        )
        .await;
    }
    // 到期前 24 小时提醒（通知有 dedup，重复调用不会重复发送）
    let reminders: Vec<Order> = sqlx::query_as(&format!(
        "SELECT {ORDER_COLUMNS} FROM billing_orders \
         WHERE status = 'partial' \
           AND COALESCE(partial_deadline, created_at + ?) > ? \
           AND COALESCE(partial_deadline, created_at + ?) <= ?"
    ))
    .bind(billing::PARTIAL_CLOSE_SECS)
    .bind(now)
    .bind(billing::PARTIAL_CLOSE_SECS)
    .bind(now + 24 * 3600)
    .fetch_all(pool)
    .await?;
    for order in reminders {
        let deadline = order
            .partial_deadline
            .unwrap_or(order.created_at + billing::PARTIAL_CLOSE_SECS);
        let topup = if order.topup_expires_at.unwrap_or(0) > now {
            format!(
                "当前补差报价 {} 元。",
                crate::membership_ops::format_cents(order.topup_cents)
            )
        } else {
            "当前补差报价已过期，请在订单页刷新补差金额。".to_string()
        };
        let _ = crate::notices::create(
            pool,
            order.tenant_id,
            "billing",
            &format!("partial-remind:{order_no}", order_no = order.order_no),
            "部分付款订单即将到期",
            &format!(
                "订单 {} 已认领 {} 元，还需补差，剩余约 {} 小时将自动关闭并转入退款处理。{}",
                order.order_no,
                crate::membership_ops::format_cents(order.paid_cents),
                ((deadline - now) / 3600).max(1),
                topup
            ),
            now,
        )
        .await;
    }
    Ok(closed)
}

/// 管理员人工确认补齐（补差流水因付款账号不一致等未自动结算时）：
/// 提供已核对的交易号（须为待认领流水），金额在剩余 ~ 剩余+0.99 元之间，记 manual 支付明细并结算。
pub async fn settle_partial_manual(
    pool: &SqlitePool,
    operator: &str,
    order_no: &str,
    trade_no: &str,
    note: &str,
    now: i64,
) -> Result<()> {
    let trade_no = trade_no.trim();
    if note.trim().is_empty() {
        bail!("人工补齐必须填写原因");
    }
    if trade_no.is_empty() {
        bail!("人工补齐必须提供已核对到账的支付宝交易号");
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let order = crate::billing_claims::load_order_admin(&mut tx, order_no).await?;
    if order.status != "partial" {
        bail!("只有部分付款（partial）订单可以人工补齐");
    }
    let remaining = order.pay_cents - order.paid_cents;
    let row: Option<(i64, String, String, String)> = sqlx::query_as(
        "SELECT amount_cents, trans_dt, other_account, status \
         FROM billing_unmatched_transactions WHERE channel = ? AND trade_no = ?",
    )
    .bind(billing::CHANNEL_ALIPAY)
    .bind(trade_no)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((amount_cents, trans_dt, other_account, status)) = row else {
        bail!("未找到该交易号的待认领流水");
    };
    if status != "pending" {
        bail!("该流水已处理（{status}），不能重复补齐");
    }
    if amount_cents < remaining || amount_cents > remaining + billing::MAX_OFFSET_CENTS {
        bail!(
            "补齐金额必须在本单剩余应付 ~ 剩余应付 + 0.99 元之间（剩余 {} 分，流水 {} 分）",
            remaining,
            amount_cents
        );
    }
    let paid_at = billing::parse_trans_dt(&trans_dt).unwrap_or(now);
    let paid_total = order.paid_cents + amount_cents;
    let overpay = (paid_total - order.pay_cents).max(0);
    let changed = sqlx::query(
        "UPDATE billing_orders SET status = 'paid', paid_at = ?, pay_trade_no = ?, \
         paid_cents = ?, overpay_cents = ?, topup_cents = 0, \
         topup_issued_at = NULL, topup_expires_at = NULL, partial_deadline = NULL, \
         first_purchase = CASE WHEN price_kind = 'first' THEN 1 ELSE first_purchase END \
         WHERE order_no = ? AND status = 'partial'",
    )
    .bind(paid_at)
    .bind(trade_no)
    .bind(paid_total)
    .bind(overpay)
    .bind(order_no)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if changed != 1 {
        bail!("订单状态已变更，补齐失败");
    }
    sqlx::query(
        "INSERT INTO billing_order_payments \
         (order_no, trade_no, amount_cents, kind, payer_account, paid_at, operator, note, created_at) \
         VALUES (?, ?, ?, 'manual', ?, ?, ?, ?, ?)",
    )
    .bind(order_no)
    .bind(trade_no)
    .bind(amount_cents)
    .bind(&other_account)
    .bind(paid_at)
    .bind(operator)
    .bind(note)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    billing::grant_order_purchase(&mut tx, &order, paid_at, now).await?;
    sqlx::query(
        "UPDATE billing_unmatched_transactions \
         SET status = 'linked', linked_order_no = ?, note = ?, resolved_by = ?, updated_at = ? \
         WHERE channel = ? AND trade_no = ? AND status = 'pending'",
    )
    .bind(order_no)
    .bind(format!("管理员人工补齐部分付款订单：{}", note.trim()))
    .bind(operator)
    .bind(now)
    .bind(billing::CHANNEL_ALIPAY)
    .bind(trade_no)
    .execute(&mut *tx)
    .await?;
    let updated_events = sqlx::query(
        "UPDATE payment_events SET outcome = 'matched', order_no = ? \
         WHERE channel = ? AND trade_no = ? AND outcome IN ('unmatched','claimed')",
    )
    .bind(order_no)
    .bind(billing::CHANNEL_ALIPAY)
    .bind(trade_no)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if updated_events == 0 {
        sqlx::query(
            "INSERT OR IGNORE INTO payment_events \
             (channel, trade_no, amount_cents, paid_at, outcome, order_no, created_at) \
             VALUES (?, ?, ?, ?, 'matched', ?, ?)",
        )
        .bind(billing::CHANNEL_ALIPAY)
        .bind(trade_no)
        .bind(amount_cents)
        .bind(&trans_dt)
        .bind(order_no)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    // 之前的认领流水在 payment_events 里同步置为 matched（B13）
    sqlx::query(
        "UPDATE payment_events SET outcome = 'matched', order_no = ? \
         WHERE channel = ? AND outcome IN ('unmatched','claimed') \
           AND trade_no IN (SELECT trade_no FROM billing_order_payments WHERE order_no = ? AND kind = 'claim')",
    )
    .bind(order_no)
    .bind(billing::CHANNEL_ALIPAY)
    .bind(order_no)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    audit::record(
        pool,
        Some(TenantId(order.tenant_id)),
        operator,
        "billing.claim.manual_settle",
        &format!("部分付款订单 {order_no} 人工补齐：流水 {trade_no}（{amount_cents} 分），{note}"),
    )
    .await?;
    if let Err(e) = crate::membership_notify::order_paid(pool, order_no).await {
        tracing::warn!("写入人工补齐到账通知失败 {order_no}: {e:#}");
    }
    if let Err(e) =
        crate::membership_downgrade::resume_if_covered(pool, TenantId(order.tenant_id), now).await
    {
        tracing::warn!("人工补齐后恢复暂停任务失败 {order_no}: {e:#}");
    }
    Ok(())
}

/// 一键撤销认领（管理端兜底）：
/// - `partial`：关闭为 `closed_refund_due` 并生成待退款任务（保留认领绑定）；
/// - 通过认领/补差结算的 `paid`：登记已完成退款单、统一撤销该订单权益（按尾部扣减重算）、订单置 `refunded`。
pub async fn revoke_claim_order(
    pool: &SqlitePool,
    operator: &str,
    order_no: &str,
    note: &str,
    now: i64,
) -> Result<()> {
    if note.trim().is_empty() {
        bail!("撤销认领必须填写原因");
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let order = crate::billing_claims::load_order_admin(&mut tx, order_no).await?;
    let claim_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM billing_order_payments WHERE order_no = ? AND released_at IS NULL",
    )
    .bind(order_no)
    .fetch_one(&mut *tx)
    .await?;
    if claim_count == 0 {
        bail!("该订单没有认领/补差支付明细，不能撤销认领");
    }
    if order.status == "partial" {
        let refund_no = close_partial_tx(&mut tx, &order, operator, note.trim(), now).await?;
        tx.commit().await?;
        audit::record(
            pool,
            Some(TenantId(order.tenant_id)),
            operator,
            "billing.claim.revoke",
            &format!("撤销部分付款认领 {order_no}，生成待退款任务 {refund_no}：{note}"),
        )
        .await?;
        let _ = crate::notices::create(
            pool,
            order.tenant_id,
            "billing",
            &format!("partial-closed:{order_no}"),
            "部分付款订单已关闭，退款待处理",
            &format!(
                "订单 {order_no} 的部分付款 {} 元已转入退款处理（退款单 {refund_no}），\
                 款项将通过线下转账退回。",
                crate::membership_ops::format_cents(order.paid_cents)
            ),
            now,
        )
        .await;
        return Ok(());
    }
    if order.status != "paid" {
        bail!("只有部分付款或已结算的认领订单可以撤销");
    }
    let refund_amount = billing::refundable_cents(&order);
    let refund_no = format!("RF{}", crate::auth::random_token(8).to_uppercase());
    sqlx::query(
        "INSERT INTO billing_refunds \
         (refund_no, order_no, tenant_id, amount_cents, channel_refund_no, status, note, operator, \
          created_at, source, trade_no, resolved_at, updated_at) \
         VALUES (?, ?, ?, ?, '', 'done', ?, ?, ?, 'claim_revoke', ?, ?, ?)",
    )
    .bind(&refund_no)
    .bind(order_no)
    .bind(order.tenant_id)
    .bind(refund_amount)
    .bind(format!("撤销认领退款：{note}"))
    .bind(operator)
    .bind(now)
    .bind(&order.pay_trade_no)
    .bind(now)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE billing_orders SET status = 'refunded', closed_at = ?, close_reason = 'claim_revoked', \
         topup_cents = 0, topup_issued_at = NULL, topup_expires_at = NULL, partial_deadline = NULL \
         WHERE order_no = ?",
    )
    .bind(now)
    .bind(order_no)
    .execute(&mut *tx)
    .await?;
    let revoked_secs = billing::revoke_order_entitlement(&mut tx, &order, now).await?;
    sqlx::query(
        "INSERT INTO membership_events \
         (tenant_id, kind, tier, days, order_no, operator, reason, new_end_at, created_at) \
         VALUES (?, 'refund', ?, 0, ?, ?, ?, NULL, ?)",
    )
    .bind(order.tenant_id)
    .bind(&order.tier)
    .bind(order_no)
    .bind(operator)
    .bind(format!(
        "撤销认领退款 {refund_amount} 分（撤销 {} 秒权益）：{note}",
        revoked_secs
    ))
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    audit::record(
        pool,
        Some(TenantId(order.tenant_id)),
        operator,
        "billing.claim.revoke",
        &format!("撤销认领订单 {order_no} 并退款 {refund_amount} 分（退款单 {refund_no}）：{note}"),
    )
    .await?;
    let _ = crate::notices::create(
        pool,
        order.tenant_id,
        "billing",
        &format!("claim-revoke:{order_no}"),
        "订单认领已撤销",
        &format!(
            "订单 {order_no} 的认领结算已由管理员撤销，款项 {} 元按线下转账退回（退款单 {refund_no}）。",
            crate::membership_ops::format_cents(refund_amount)
        ),
        now,
    )
    .await;
    Ok(())
}

/// 退款任务（管理端查看与线下打款后登记）。
#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct RefundRow {
    pub refund_no: String,
    pub order_no: String,
    pub tenant_id: i64,
    pub amount_cents: i64,
    pub channel_refund_no: String,
    pub status: String,
    pub note: String,
    pub operator: String,
    pub source: String,
    pub trade_no: String,
    pub created_at: i64,
    pub resolved_at: Option<i64>,
}

pub async fn list_refunds(pool: &SqlitePool, status: &str, limit: i64) -> Result<Vec<RefundRow>> {
    let rows = if status.trim().is_empty() {
        sqlx::query_as::<_, RefundRow>(
            "SELECT refund_no, order_no, tenant_id, amount_cents, channel_refund_no, status, \
                    note, operator, source, trade_no, created_at, resolved_at \
             FROM billing_refunds ORDER BY id DESC LIMIT ?",
        )
        .bind(limit.clamp(1, 500))
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_as::<_, RefundRow>(
            "SELECT refund_no, order_no, tenant_id, amount_cents, channel_refund_no, status, \
                    note, operator, source, trade_no, created_at, resolved_at \
             FROM billing_refunds WHERE status = ? ORDER BY id DESC LIMIT ?",
        )
        .bind(status.trim())
        .bind(limit.clamp(1, 500))
        .fetch_all(pool)
        .await?
    };
    Ok(rows)
}

/// 完成一笔待打款退款任务（管理员线下转账后登记）。
/// - `partial_closed`：订单从 `closed_refund_due` 置为 `refunded`；
/// - `duplicate`：原已支付订单保持 `paid`（不影响原权益），只登记退款完成。
pub async fn complete_refund_task(
    pool: &SqlitePool,
    operator: &str,
    refund_no: &str,
    channel_refund_no: &str,
    note: &str,
    now: i64,
) -> Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let row: Option<(String, i64, i64, String, String, String)> = sqlx::query_as(
        "SELECT order_no, tenant_id, amount_cents, status, source, trade_no \
         FROM billing_refunds WHERE refund_no = ?",
    )
    .bind(refund_no)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((order_no, tenant_id, amount_cents, status, source, _trade_no)) = row else {
        bail!("退款任务不存在");
    };
    if status != "pending" {
        bail!("该退款任务已处理（{status}）");
    }
    sqlx::query(
        "UPDATE billing_refunds SET status = 'done', channel_refund_no = ?, operator = ?, \
         note = CASE WHEN note = '' THEN ? ELSE note || '；' || ? END, \
         resolved_at = ?, updated_at = ? WHERE refund_no = ? AND status = 'pending'",
    )
    .bind(channel_refund_no)
    .bind(operator)
    .bind(note.trim())
    .bind(note.trim())
    .bind(now)
    .bind(now)
    .bind(refund_no)
    .execute(&mut *tx)
    .await?;
    if source == "partial_closed" {
        sqlx::query(
            "UPDATE billing_orders SET status = 'refunded' \
             WHERE order_no = ? AND status = 'closed_refund_due'",
        )
        .bind(&order_no)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO membership_events \
             (tenant_id, kind, tier, days, order_no, operator, reason, new_end_at, created_at) \
             VALUES (?, 'refund', '', 0, ?, ?, ?, NULL, ?)",
        )
        .bind(tenant_id)
        .bind(&order_no)
        .bind(operator)
        .bind(format!("部分付款关闭退款完成 {amount_cents} 分：{note}"))
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    audit::record(
        pool,
        Some(TenantId(tenant_id)),
        operator,
        "billing.refund.complete",
        &format!(
            "退款任务 {refund_no} 完成：订单 {order_no} 退 {amount_cents} 分（来源 {source}，线下单号 {channel_refund_no}）：{note}"
        ),
    )
    .await?;
    let _ = crate::notices::create(
        pool,
        tenant_id,
        "billing",
        &format!("refund-done:{refund_no}"),
        "退款已完成",
        &format!(
            "订单 {order_no} 的退款 {} 元已完成线下转账（退款单 {refund_no}），请留意到账。",
            crate::membership_ops::format_cents(amount_cents)
        ),
        now,
    )
    .await;
    Ok(())
}

/// 运营任务（P3-6）。
#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct TaskRow {
    pub id: i64,
    pub kind: String,
    pub ref_no: String,
    pub priority: i64,
    pub status: String,
    pub suggestion: String,
    pub due_at: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub resolved_by: String,
    pub resolved_at: Option<i64>,
}

/// 同步运营任务队列：自动派生未处理事项、去重、自动关闭已解决事项、超时告警。
pub async fn sync_tasks(pool: &SqlitePool, now: i64) -> Result<()> {
    // 待认领流水超过 10 分钟仍 pending → 建任务（由管理员决定关联/补开/忽略）
    sqlx::query(
        "INSERT OR IGNORE INTO billing_ops_tasks \
         (kind, ref_no, priority, status, suggestion, due_at, created_at, updated_at) \
         SELECT 'unmatched', u.trade_no, 2, 'open', \
                '待认领流水 ' || u.amount_cents || ' 分（' || u.reason || '），请在待认领列表关联订单/补开/忽略', \
                u.created_at + 86400, ?, ? \
         FROM billing_unmatched_transactions u \
         WHERE u.status = 'pending' AND u.channel = ? AND u.created_at < ? - 600",
    )
    .bind(now)
    .bind(now)
    .bind(billing::CHANNEL_ALIPAY)
    .bind(now)
    .execute(pool)
    .await?;
    // 部分付款未完成 → 建任务（到期时间 = 补差截止时间）
    sqlx::query(
        "INSERT OR IGNORE INTO billing_ops_tasks \
         (kind, ref_no, priority, status, suggestion, due_at, created_at, updated_at) \
         SELECT 'partial', o.order_no, 2, 'open', \
                '部分付款已认领 ' || o.paid_cents || ' 分，待补差 ' || o.topup_cents || \
                ' 分；可提醒用户补差、人工补齐或关闭转退款', \
                COALESCE(o.partial_deadline, o.created_at + ?), ?, ? \
         FROM billing_orders o WHERE o.status = 'partial'",
    )
    .bind(billing::PARTIAL_CLOSE_SECS)
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?;
    // 待打款退款任务 → 建任务（优先级 1）
    sqlx::query(
        "INSERT OR IGNORE INTO billing_ops_tasks \
         (kind, ref_no, priority, status, suggestion, due_at, created_at, updated_at) \
         SELECT 'refund', r.refund_no, 1, 'open', \
                '退款待打款：订单 ' || r.order_no || '，' || r.amount_cents || ' 分（来源 ' || r.source || \
                '），线下转账后点「完成退款」登记单号', \
                r.created_at + 86400, ?, ? \
         FROM billing_refunds r WHERE r.status = 'pending'",
    )
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?;
    // 日终对账失败 → 建任务（优先级 1）
    sqlx::query(
        "INSERT OR IGNORE INTO billing_ops_tasks \
         (kind, ref_no, priority, status, suggestion, due_at, created_at, updated_at) \
         SELECT 'daily_close', d.day, 1, 'open', \
                '日终对账失败：' || d.alerts || '；系统会自动重试，持续失败请检查支付宝配置/网络', \
                d.checked_at + 3600, ?, ? \
         FROM billing_daily_closes d WHERE d.status = 'failed'",
    )
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?;

    // 自动关闭已解决的事项
    sqlx::query(
        "UPDATE billing_ops_tasks SET status = 'auto_resolved', resolved_at = ?, updated_at = ? \
         WHERE status = 'open' AND kind = 'unmatched' \
           AND NOT EXISTS (SELECT 1 FROM billing_unmatched_transactions u \
                           WHERE u.trade_no = billing_ops_tasks.ref_no AND u.status = 'pending')",
    )
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?;
    sqlx::query(
        "UPDATE billing_ops_tasks SET status = 'auto_resolved', resolved_at = ?, updated_at = ? \
         WHERE status = 'open' AND kind = 'partial' \
           AND NOT EXISTS (SELECT 1 FROM billing_orders o \
                           WHERE o.order_no = billing_ops_tasks.ref_no AND o.status = 'partial')",
    )
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?;
    sqlx::query(
        "UPDATE billing_ops_tasks SET status = 'auto_resolved', resolved_at = ?, updated_at = ? \
         WHERE status = 'open' AND kind = 'refund' \
           AND NOT EXISTS (SELECT 1 FROM billing_refunds r \
                           WHERE r.refund_no = billing_ops_tasks.ref_no AND r.status = 'pending')",
    )
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?;
    sqlx::query(
        "UPDATE billing_ops_tasks SET status = 'auto_resolved', resolved_at = ?, updated_at = ? \
         WHERE status = 'open' AND kind = 'daily_close' \
           AND NOT EXISTS (SELECT 1 FROM billing_daily_closes d \
                           WHERE d.day = billing_ops_tasks.ref_no AND d.status = 'failed')",
    )
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?;

    // 超时未处理告警
    let (overdue,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM billing_ops_tasks WHERE status = 'open' AND due_at > 0 AND due_at < ?",
    )
    .bind(now)
    .fetch_one(pool)
    .await?;
    if overdue > 0 {
        tracing::warn!(overdue, "有 {overdue} 项支付运营任务已超时未处理");
    }
    Ok(())
}

pub async fn list_tasks(pool: &SqlitePool, status: &str, limit: i64) -> Result<Vec<TaskRow>> {
    let rows = if status.trim().is_empty() {
        sqlx::query_as::<_, TaskRow>(
            "SELECT id, kind, ref_no, priority, status, suggestion, due_at, created_at, \
                    updated_at, resolved_by, resolved_at \
             FROM billing_ops_tasks ORDER BY (status = 'open') DESC, priority ASC, due_at ASC LIMIT ?",
        )
        .bind(limit.clamp(1, 500))
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_as::<_, TaskRow>(
            "SELECT id, kind, ref_no, priority, status, suggestion, due_at, created_at, \
                    updated_at, resolved_by, resolved_at \
             FROM billing_ops_tasks WHERE status = ? ORDER BY priority ASC, due_at ASC LIMIT ?",
        )
        .bind(status.trim())
        .bind(limit.clamp(1, 500))
        .fetch_all(pool)
        .await?
    };
    Ok(rows)
}

pub async fn complete_task(
    pool: &SqlitePool,
    operator: &str,
    id: i64,
    note: &str,
    now: i64,
) -> Result<()> {
    let n = sqlx::query(
        "UPDATE billing_ops_tasks SET status = 'manual_done', resolved_by = ?, resolved_at = ?, \
         updated_at = ?, suggestion = CASE WHEN ? = '' THEN suggestion ELSE suggestion || '｜已处理：' || ? END \
         WHERE id = ? AND status = 'open'",
    )
    .bind(operator)
    .bind(now)
    .bind(now)
    .bind(note.trim())
    .bind(note.trim())
    .bind(id)
    .execute(pool)
    .await?
    .rows_affected();
    if n == 0 {
        bail!("任务不存在或已处理");
    }
    audit::record(
        pool,
        None,
        operator,
        "billing.task.done",
        &format!("运营任务 #{id} 标记完成：{note}"),
    )
    .await?;
    Ok(())
}

/// 观测指标（管理端总览）：积压、待退款、日终失败、24 小时成交等。
pub async fn metrics(pool: &SqlitePool, now: i64) -> Result<serde_json::Value> {
    let unmatched_pending: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM billing_unmatched_transactions WHERE status = 'pending'",
    )
    .fetch_one(pool)
    .await?;
    let unmatched_24h: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM billing_unmatched_transactions \
         WHERE status = 'pending' AND created_at > ?",
    )
    .bind(now - 86_400)
    .fetch_one(pool)
    .await?;
    let partial_open: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM billing_orders WHERE status = 'partial'")
            .fetch_one(pool)
            .await?;
    let closed_refund_due: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM billing_orders WHERE status = 'closed_refund_due'",
    )
    .fetch_one(pool)
    .await?;
    let (refunds_pending, refunds_amount): (i64, Option<i64>) = sqlx::query_as(
        "SELECT COUNT(*), COALESCE(SUM(amount_cents), 0) FROM billing_refunds WHERE status = 'pending'",
    )
    .fetch_one(pool)
    .await?;
    let daily_failed: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM billing_daily_closes WHERE status = 'failed'")
            .fetch_one(pool)
            .await?;
    let tasks_open: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM billing_ops_tasks WHERE status = 'open'")
            .fetch_one(pool)
            .await?;
    let tasks_overdue: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM billing_ops_tasks WHERE status = 'open' AND due_at > 0 AND due_at < ?",
    )
    .bind(now)
    .fetch_one(pool)
    .await?;
    let paid_24h: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM billing_orders WHERE status = 'paid' AND paid_at > ?",
    )
    .bind(now - 86_400)
    .fetch_one(pool)
    .await?;
    let empty_payer: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM billing_unmatched_transactions \
         WHERE created_at > ? AND TRIM(other_account) = ''",
    )
    .bind(now - 7 * 86_400)
    .fetch_one(pool)
    .await?;
    Ok(serde_json::json!({
        "unmatched_pending": unmatched_pending,
        "unmatched_pending_24h": unmatched_24h,
        "partial_open": partial_open,
        "closed_refund_due": closed_refund_due,
        "refunds_pending": refunds_pending,
        "refunds_pending_amount_cents": refunds_amount.unwrap_or(0),
        "daily_close_failed": daily_failed,
        "tasks_open": tasks_open,
        "tasks_overdue": tasks_overdue,
        "paid_orders_24h": paid_24h,
        "unmatched_empty_payer_7d": empty_payer,
    }))
}
