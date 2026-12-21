//! 误付认领与补差自动开通（P1/P3）。
//!
//! 流程：用户在订单详情发起「误付认领」→ 扫描该订单时间窗内未匹配的待认领流水
//! （只返回候选 id / 金额 / 时间 / 脱敏付款账号，不返回完整交易号）→ 用户从支付宝账单
//! 填入交易号（完整或后 8 位）确认认领 → 金额 ≤ 剩余则订单转 `partial` 并生成唯一补差金额
//! （24 小时有效，到期可刷新；72 小时未补齐自动关闭转入待退款任务）；金额在剩余 ~ 剩余+0.99 元
//! 之间则直接结算并记录多付金额。已支付订单的重复付款可转同档续费或申请退款任务。
//!
//! 约束：
//! - 认领窗口：到账时间起 7 天内（`CLAIM_WINDOW_SECS`），订单级为过期后 7 天内；
//! - 单订单最多认领 3 次；金额 ≤ 剩余应付 + 99 分，超过拒绝转申诉；
//! - 认领必须提供交易号后 8 位或完整交易号（防冒领）；
//! - 补差金额唯一（避开应付金额、其他有效补差金额与整数元），付款账号非空且不一致才转人工。

use anyhow::{Result, bail};
use rand::Rng;
use serde::Serialize;
use sqlx::{SqliteConnection, SqlitePool};

use crate::audit;
use crate::billing::{self, MAX_OFFSET_CENTS, ORDER_COLUMNS, Order};
use crate::models::TenantId;

/// 认领步骤允许的订单状态（P3-3 扩展到取消单与 partial；已支付的重复付款走单独入口）。
fn ensure_claimable(order: &Order, now: i64) -> Result<()> {
    match order.status.as_str() {
        "pending" | "expired" | "cancelled" | "partial" => {}
        "paid" => bail!("订单已支付，如为重复付款请选择「转续费」或「申请退款」"),
        "refunded" | "closed_refund_due" => bail!("订单已关闭或已退款，不能认领"),
        other => bail!("当前订单状态（{other}）不能认领"),
    }
    if order.status == "partial" {
        let deadline = order
            .partial_deadline
            .unwrap_or(order.created_at + billing::PARTIAL_CLOSE_SECS);
        if now > deadline {
            bail!("已超过补差截止时间，订单将自动关闭并进入退款处理");
        }
    } else if now > order.expires_at + billing::CLAIM_WINDOW_SECS {
        bail!("已超过误付认领时限（订单过期后 7 天内），请提交申诉由管理员人工处理");
    }
    Ok(())
}

pub(crate) async fn load_order(
    conn: &mut SqliteConnection,
    tenant_id: i64,
    order_no: &str,
) -> Result<Order> {
    sqlx::query_as(&format!(
        "SELECT {ORDER_COLUMNS} FROM billing_orders WHERE tenant_id = ? AND order_no = ?"
    ))
    .bind(tenant_id)
    .bind(order_no)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| anyhow::anyhow!("订单不存在"))
}

pub(crate) async fn load_order_admin(conn: &mut SqliteConnection, order_no: &str) -> Result<Order> {
    sqlx::query_as(&format!(
        "SELECT {ORDER_COLUMNS} FROM billing_orders WHERE order_no = ?"
    ))
    .bind(order_no)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| anyhow::anyhow!("订单不存在"))
}

fn mask_account(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = t.chars().collect();
    if chars.len() <= 4 {
        return "*".repeat(chars.len());
    }
    let head: String = chars[..2].iter().collect();
    let tail: String = chars[chars.len() - 2..].iter().collect();
    format!("{head}***{tail}")
}

/// 一条可认领的误付流水（扫描结果）。不返回完整交易号，防止任意用户抢认领他人付款。
#[derive(Debug, Clone, Serialize)]
pub struct ClaimCandidate {
    /// 待认领流水 id（认领时回传）
    pub candidate_id: i64,
    pub amount_cents: i64,
    pub trans_dt: String,
    pub paid_at: i64,
    pub other_account_masked: String,
}

/// 校验用户填写的付款凭证：完整交易号，或交易号后 8 位及以上。
fn verify_credential(trade_no: &str, input: &str) -> Result<()> {
    let t: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    if t.is_empty() {
        bail!("请填写支付宝账单里的交易号（完整或后 8 位）");
    }
    if t == trade_no {
        return Ok(());
    }
    if t.chars().count() < 8 {
        bail!("交易号至少填写后 8 位，或填写完整交易号");
    }
    if trade_no.ends_with(&t) {
        return Ok(());
    }
    bail!("交易号与所选付款记录不一致，请从支付宝账单核对后重试")
}

/// 扫描该订单可认领的待认领流水：同渠道、仍 pending、非收款码以外收入，
/// 付款时间落在「下单前 30 秒 ~ 现在」且未超过认领窗口，金额 ≤ 剩余应付 + 0.99 元。
/// 已支付订单返回可处理的重复付款候选（金额在应付 ±0.99 元）。
pub async fn scan_candidates(
    pool: &SqlitePool,
    tenant: TenantId,
    order_no: &str,
    now: i64,
) -> Result<Vec<ClaimCandidate>> {
    let mut conn = pool.acquire().await?;
    let order = load_order(&mut conn, tenant.0, order_no).await?;
    if order.status == "paid" {
        return scan_duplicate_candidates(&mut conn, &order, now).await;
    }
    ensure_claimable(&order, now)?;
    let remaining = (order.pay_cents - order.paid_cents).max(0);
    if remaining <= 0 {
        bail!("订单已无需补差");
    }
    let max_amount = remaining + MAX_OFFSET_CENTS;
    let earliest = order.created_at - billing::MATCH_LOOKBACK_SECS;
    let (earliest_s, now_s) = billing::format_dt(earliest, now);
    let rows: Vec<(i64, String, i64, String, String)> = sqlx::query_as(
        "SELECT u.id, u.trade_no, u.amount_cents, u.trans_dt, u.other_account \
         FROM billing_unmatched_transactions u \
         WHERE u.channel = ? AND u.status = 'pending' AND u.reason <> 'non_qr_income' \
           AND u.amount_cents > 0 AND u.amount_cents <= ? \
           AND u.trans_dt >= ? AND u.trans_dt <= ? \
           AND NOT EXISTS (SELECT 1 FROM billing_order_payments p \
                           WHERE p.trade_no = u.trade_no AND p.released_at IS NULL) \
         ORDER BY u.id DESC LIMIT 200",
    )
    .bind(billing::CHANNEL_ALIPAY)
    .bind(max_amount)
    .bind(&earliest_s)
    .bind(&now_s)
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Vec::new();
    for (id, _trade_no, amount_cents, trans_dt, other_account) in rows {
        let Some(paid_at) = billing::parse_trans_dt(&trans_dt) else {
            continue;
        };
        if paid_at < earliest || paid_at > now {
            continue;
        }
        if now > paid_at + billing::CLAIM_WINDOW_SECS {
            continue;
        }
        out.push(ClaimCandidate {
            candidate_id: id,
            amount_cents,
            trans_dt,
            paid_at,
            other_account_masked: mask_account(&other_account),
        });
    }
    out.sort_by_key(|b| std::cmp::Reverse(b.paid_at));
    Ok(out)
}

async fn scan_duplicate_candidates(
    conn: &mut SqliteConnection,
    order: &Order,
    now: i64,
) -> Result<Vec<ClaimCandidate>> {
    let earliest = order.created_at - billing::MATCH_LOOKBACK_SECS;
    let min_amount = (order.pay_cents - MAX_OFFSET_CENTS).max(1);
    let max_amount = order.pay_cents + MAX_OFFSET_CENTS;
    let (earliest_s, now_s) = billing::format_dt(earliest, now);
    let rows: Vec<(i64, String, i64, String, String)> = sqlx::query_as(
        "SELECT u.id, u.trade_no, u.amount_cents, u.trans_dt, u.other_account \
         FROM billing_unmatched_transactions u \
         WHERE u.channel = ? AND u.status = 'pending' AND u.reason <> 'non_qr_income' \
           AND u.amount_cents >= ? AND u.amount_cents <= ? \
           AND u.trans_dt >= ? AND u.trans_dt <= ? \
           AND NOT EXISTS (SELECT 1 FROM billing_order_payments p \
                           WHERE p.trade_no = u.trade_no AND p.released_at IS NULL) \
         ORDER BY u.id DESC LIMIT 200",
    )
    .bind(billing::CHANNEL_ALIPAY)
    .bind(min_amount)
    .bind(max_amount)
    .bind(&earliest_s)
    .bind(&now_s)
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Vec::new();
    for (id, _trade_no, amount_cents, trans_dt, other_account) in rows {
        let Some(paid_at) = billing::parse_trans_dt(&trans_dt) else {
            continue;
        };
        if paid_at < earliest || paid_at > now + 60 {
            continue;
        }
        if now > paid_at + billing::CLAIM_WINDOW_SECS {
            continue;
        }
        out.push(ClaimCandidate {
            candidate_id: id,
            amount_cents,
            trans_dt,
            paid_at,
            other_account_masked: mask_account(&other_account),
        });
    }
    out.sort_by_key(|b| std::cmp::Reverse(b.paid_at));
    Ok(out)
}

/// 为部分付款订单分配唯一补差金额：剩余 + 1..=99 分，跳过整数元、所有被占用金额与旧报价。
async fn allocate_topup(
    tx: &mut SqliteConnection,
    pay_cents: i64,
    paid_cents: i64,
    old_topup: i64,
    now: i64,
) -> Result<i64> {
    let remaining = pay_cents - paid_cents;
    if remaining <= 0 {
        bail!("订单已无需补差");
    }
    let mut taken = billing::taken_pay_cents(&mut *tx, now).await?;
    if old_topup > 0 {
        taken.push(old_topup);
    }
    let start = rand::thread_rng().gen_range(1..=MAX_OFFSET_CENTS);
    for k in 0..MAX_OFFSET_CENTS {
        let o = (start - 1 + k) % MAX_OFFSET_CENTS + 1;
        let candidate = remaining + o;
        if candidate % 100 != 0 && !taken.contains(&candidate) {
            return Ok(candidate);
        }
    }
    bail!("当前补差金额分配已满，请稍后再试")
}

struct UnmatchedRow {
    trade_no: String,
    amount_cents: i64,
    trans_dt: String,
    other_account: String,
    status: String,
    reason: String,
}

async fn load_unmatched(tx: &mut SqliteConnection, candidate_id: i64) -> Result<UnmatchedRow> {
    let row: Option<(String, i64, String, String, String, String)> = sqlx::query_as(
        "SELECT trade_no, amount_cents, trans_dt, other_account, status, reason \
         FROM billing_unmatched_transactions WHERE id = ? AND channel = ?",
    )
    .bind(candidate_id)
    .bind(billing::CHANNEL_ALIPAY)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((trade_no, amount_cents, trans_dt, other_account, status, reason)) = row else {
        bail!("未找到该付款记录，请重新扫描");
    };
    Ok(UnmatchedRow {
        trade_no,
        amount_cents,
        trans_dt,
        other_account,
        status,
        reason,
    })
}

/// 用户确认认领一笔误付流水（必须提供候选 id 与交易号凭证）。
///
/// - 金额在 `(剩余, 剩余 + 0.99 元]`：直接结算并记录多付金额；
/// - 金额 `≤ 剩余`：累加已付、订单转 `partial`，生成唯一补差金额；
/// - 金额 `> 剩余 + 0.99 元`：拒绝，提示走申诉。
pub async fn claim_payment(
    pool: &SqlitePool,
    tenant: TenantId,
    order_no: &str,
    candidate_id: i64,
    trade_no_input: &str,
    now: i64,
) -> Result<Order> {
    if candidate_id <= 0 {
        bail!("请重新扫描并选择要认领的付款记录");
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let order = load_order(&mut tx, tenant.0, order_no).await?;
    ensure_claimable(&order, now)?;
    if order.claim_count >= billing::MAX_CLAIMS_PER_ORDER {
        bail!(
            "该订单认领次数已达上限（{} 次）",
            billing::MAX_CLAIMS_PER_ORDER
        );
    }
    let remaining = order.pay_cents - order.paid_cents;
    if remaining <= 0 {
        bail!("订单已无需补差");
    }
    let row = load_unmatched(&mut tx, candidate_id).await?;
    if row.status != "pending" {
        bail!("该流水已处理（{}），不能重复认领", row.status);
    }
    if row.reason == "non_qr_income" {
        bail!("非收款码收入不能认领");
    }
    verify_credential(&row.trade_no, trade_no_input)?;
    let trade_no = row.trade_no.clone();
    let amount_cents = row.amount_cents;
    let other_account = row.other_account.clone();
    let trans_dt = row.trans_dt.clone();
    let Some(paid_at) = billing::parse_trans_dt(&trans_dt) else {
        bail!("流水时间无法解析：{trans_dt}");
    };
    let earliest = order.created_at - billing::MATCH_LOOKBACK_SECS;
    if paid_at < earliest || paid_at > now + 60 {
        bail!("该流水的付款时间不在本订单可认领时间窗内");
    }
    if now > paid_at + billing::CLAIM_WINDOW_SECS {
        bail!("该流水已超过误付认领时限（到账后 7 天内），请提交申诉");
    }
    if amount_cents <= 0 {
        bail!("流水金额无效");
    }
    if amount_cents > remaining + MAX_OFFSET_CENTS {
        bail!(
            "认领金额超过订单剩余应付 + 0.99 元（剩余 {} 分），请提交申诉由管理员人工处理",
            remaining
        );
    }
    let used: Option<(i64,)> = sqlx::query_as(
        "SELECT id FROM billing_order_payments WHERE trade_no = ? AND released_at IS NULL",
    )
    .bind(&trade_no)
    .fetch_optional(&mut *tx)
    .await?;
    if used.is_some() {
        bail!("该交易号已被其他订单认领");
    }
    // 认领明细（先插，唯一索引兜底并发冲突）
    sqlx::query(
        "INSERT INTO billing_order_payments \
         (order_no, trade_no, amount_cents, kind, payer_account, paid_at, created_at) \
         VALUES (?, ?, ?, 'claim', ?, ?, ?)",
    )
    .bind(order_no)
    .bind(&trade_no)
    .bind(amount_cents)
    .bind(&other_account)
    .bind(paid_at)
    .bind(now)
    .execute(&mut *tx)
    .await?;

    if amount_cents >= remaining {
        // 直接结算：记录多付金额（≤ 99 分）
        let paid_total = order.paid_cents + amount_cents;
        let overpay = (paid_total - order.pay_cents).max(0);
        let changed = sqlx::query(
            "UPDATE billing_orders SET status = 'paid', paid_at = ?, pay_trade_no = ?, \
             paid_cents = ?, overpay_cents = ?, topup_cents = 0, \
             topup_issued_at = NULL, topup_expires_at = NULL, partial_deadline = NULL, \
             claim_count = claim_count + 1, \
             first_purchase = CASE WHEN price_kind = 'first' THEN 1 ELSE first_purchase END \
             WHERE order_no = ? AND status IN ('pending','expired','cancelled','partial')",
        )
        .bind(paid_at)
        .bind(&trade_no)
        .bind(paid_total)
        .bind(overpay)
        .bind(order_no)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if changed != 1 {
            bail!("订单状态已变更，认领失败");
        }
        billing::grant_order_purchase(&mut tx, &order, paid_at, paid_at).await?;
        sqlx::query(
            "UPDATE billing_unmatched_transactions \
             SET status = 'linked', linked_order_no = ?, note = ?, resolved_by = ?, updated_at = ? \
             WHERE channel = ? AND id = ? AND status = 'pending'",
        )
        .bind(order_no)
        .bind("用户误付认领：金额足够直接结算")
        .bind(format!("user:{}", tenant.0))
        .bind(now)
        .bind(billing::CHANNEL_ALIPAY)
        .bind(candidate_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE payment_events SET outcome = 'matched', order_no = ? \
             WHERE channel = ? AND trade_no = ? AND outcome IN ('unmatched','claimed')",
        )
        .bind(order_no)
        .bind(billing::CHANNEL_ALIPAY)
        .bind(&trade_no)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        audit::record(
            pool,
            Some(tenant),
            "",
            "billing.claim.settle",
            &format!(
                "订单 {order_no} 认领流水 {trade_no}（{amount_cents} 分）直接结算，多付 {overpay} 分"
            ),
        )
        .await?;
        if let Err(e) = crate::membership_notify::order_paid(pool, order_no).await {
            tracing::warn!("写入认领结算到账通知失败 {order_no}: {e:#}");
        }
        if let Err(e) = crate::membership_downgrade::resume_if_covered(pool, tenant, now).await {
            tracing::warn!("认领结算后恢复暂停任务失败 {order_no}: {e:#}");
        }
    } else {
        // 部分付款：累计已付并生成唯一补差金额；首次认领设置 72 小时补差截止时间
        let new_paid = order.paid_cents + amount_cents;
        let deadline = order
            .partial_deadline
            .unwrap_or(now + billing::PARTIAL_CLOSE_SECS);
        let topup =
            allocate_topup(&mut tx, order.pay_cents, new_paid, order.topup_cents, now).await?;
        let expires_at = (now + billing::TOPUP_TTL_SECS).min(deadline);
        let changed = sqlx::query(
            "UPDATE billing_orders SET status = 'partial', paid_cents = ?, topup_cents = ?, \
             topup_issued_at = ?, topup_expires_at = ?, claim_count = claim_count + 1, \
             partial_deadline = COALESCE(partial_deadline, ?), \
             first_purchase = CASE WHEN price_kind = 'first' THEN 1 ELSE first_purchase END \
             WHERE order_no = ? AND status IN ('pending','expired','cancelled','partial')",
        )
        .bind(new_paid)
        .bind(topup)
        .bind(now)
        .bind(expires_at)
        .bind(deadline)
        .bind(order_no)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if changed != 1 {
            bail!("订单状态已变更，认领失败");
        }
        sqlx::query(
            "UPDATE billing_unmatched_transactions \
             SET status = 'claimed', linked_order_no = ?, note = ?, resolved_by = ?, updated_at = ? \
             WHERE channel = ? AND id = ? AND status = 'pending'",
        )
        .bind(order_no)
        .bind("用户误付认领：待补差")
        .bind(format!("user:{}", tenant.0))
        .bind(now)
        .bind(billing::CHANNEL_ALIPAY)
        .bind(candidate_id)
        .execute(&mut *tx)
        .await?;
        // 认领流水在支付事件里标记为 claimed（B13），订单最终结算/关闭时再流转
        sqlx::query(
            "UPDATE payment_events SET outcome = 'claimed', order_no = ? \
             WHERE channel = ? AND trade_no = ? AND outcome = 'unmatched'",
        )
        .bind(order_no)
        .bind(billing::CHANNEL_ALIPAY)
        .bind(&trade_no)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        audit::record(
            pool,
            Some(tenant),
            "",
            "billing.claim.partial",
            &format!(
                "订单 {order_no} 认领流水 {trade_no}（{amount_cents} 分），已付 {new_paid} 分，\
                 待补差 {topup} 分（含识别尾差）"
            ),
        )
        .await?;
        if let Err(e) = crate::notices::create(
            pool,
            tenant.0,
            "billing",
            &format!("partial-created:{order_no}:{}", order.claim_count + 1),
            "已认领部分付款，请补差",
            &format!(
                "订单 {order_no} 已认领 {} 元，还需补差 {} 元（含识别尾差），\
                 请按订单页显示的补差金额付款，{} 小时内完成，超时将自动关闭并进入退款处理。",
                crate::membership_ops::format_cents(new_paid),
                crate::membership_ops::format_cents(topup),
                billing::PARTIAL_CLOSE_SECS / 3600
            ),
            now,
        )
        .await
        {
            tracing::warn!("写入部分付款提醒失败 {order_no}: {e:#}");
        }
    }
    let mut conn = pool.acquire().await?;
    load_order(&mut conn, tenant.0, order_no).await
}

/// 重复付款处理（P3-3）：`action = "renew"` 转同套餐同周期续费，`"refund"` 生成待退款任务。
pub async fn claim_duplicate_payment(
    pool: &SqlitePool,
    tenant: TenantId,
    order_no: &str,
    candidate_id: i64,
    trade_no_input: &str,
    action: &str,
    now: i64,
) -> Result<Order> {
    if action != "renew" && action != "refund" {
        bail!("请选择处理方式：转为续费或申请退款");
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let order = load_order(&mut tx, tenant.0, order_no).await?;
    if order.status != "paid" {
        bail!("只有已支付订单可以处理重复付款");
    }
    let row = load_unmatched(&mut tx, candidate_id).await?;
    if row.status != "pending" {
        bail!("该流水已处理（{}），不能重复认领", row.status);
    }
    if row.reason == "non_qr_income" {
        bail!("非收款码收入不能认领");
    }
    verify_credential(&row.trade_no, trade_no_input)?;
    let trade_no = row.trade_no.clone();
    let amount_cents = row.amount_cents;
    let trans_dt = row.trans_dt.clone();
    let other_account = row.other_account.clone();
    let Some(paid_at) = billing::parse_trans_dt(&trans_dt) else {
        bail!("流水时间无法解析：{trans_dt}");
    };
    if paid_at < order.created_at - billing::MATCH_LOOKBACK_SECS || paid_at > now + 60 {
        bail!("该流水的付款时间不在本订单可处理时间窗内");
    }
    if now > paid_at + billing::CLAIM_WINDOW_SECS {
        bail!("该流水已超过处理时限（到账后 7 天内），请提交申诉");
    }
    if amount_cents < (order.pay_cents - MAX_OFFSET_CENTS).max(1)
        || amount_cents > order.pay_cents + MAX_OFFSET_CENTS
    {
        bail!("该笔付款金额与原订单应付金额差距较大，请提交申诉由管理员核对");
    }
    let used: Option<(i64,)> = sqlx::query_as(
        "SELECT id FROM billing_order_payments WHERE trade_no = ? AND released_at IS NULL",
    )
    .bind(&trade_no)
    .fetch_optional(&mut *tx)
    .await?;
    if used.is_some() {
        bail!("该交易号已被其他订单认领");
    }

    if action == "refund" {
        sqlx::query(
            "INSERT INTO billing_order_payments \
             (order_no, trade_no, amount_cents, kind, payer_account, paid_at, note, created_at) \
             VALUES (?, ?, ?, 'claim', ?, ?, '重复付款申请退款', ?)",
        )
        .bind(order_no)
        .bind(&trade_no)
        .bind(amount_cents)
        .bind(&other_account)
        .bind(paid_at)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        let refund_no = format!("RF{}", crate::auth::random_token(8).to_uppercase());
        sqlx::query(
            "INSERT INTO billing_refunds \
             (refund_no, order_no, tenant_id, amount_cents, channel_refund_no, status, note, operator, \
              created_at, source, trade_no, updated_at) \
             VALUES (?, ?, ?, ?, '', 'pending', ?, 'user', ?, 'duplicate', ?, ?)",
        )
        .bind(&refund_no)
        .bind(order_no)
        .bind(order.tenant_id)
        .bind(amount_cents)
        .bind("重复付款申请退款：待线下打款")
        .bind(now)
        .bind(&trade_no)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE billing_unmatched_transactions \
             SET status = 'linked', linked_order_no = ?, note = ?, resolved_by = ?, updated_at = ? \
             WHERE channel = ? AND id = ? AND status = 'pending'",
        )
        .bind(order_no)
        .bind(format!("重复付款：已申请退款（退款单 {refund_no}）"))
        .bind(format!("user:{}", tenant.0))
        .bind(now)
        .bind(billing::CHANNEL_ALIPAY)
        .bind(candidate_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        audit::record(
            pool,
            Some(tenant),
            "",
            "billing.claim.duplicate_refund",
            &format!(
                "订单 {order_no} 重复付款 {amount_cents} 分（流水 {trade_no}）申请退款，退款单 {refund_no}"
            ),
        )
        .await?;
        let _ = crate::notices::create(
            pool,
            tenant.0,
            "billing",
            &format!("duplicate-refund:{refund_no}"),
            "重复付款退款已受理",
            &format!(
                "订单 {order_no} 的重复付款 {} 元已登记退款（退款单 {refund_no}），\
                 款项将通过线下转账退回，请留意到账。",
                crate::membership_ops::format_cents(amount_cents)
            ),
            now,
        )
        .await;
        let mut conn = pool.acquire().await?;
        return load_order(&mut conn, tenant.0, order_no).await;
    }

    // 转续费：重复付款金额须能覆盖原套餐同周期的常规牌价（允许 0–99 分偏移）
    let tier = crate::membership::Tier::from_plan(&order.tier)
        .ok_or_else(|| anyhow::anyhow!("原订单套餐无效，无法转续费"))?;
    let Some(regular) = billing::period_price_cents(tier, order.months) else {
        bail!("原订单周期不支持续费，请改选申请退款");
    };
    if amount_cents < regular - MAX_OFFSET_CENTS || amount_cents > regular + MAX_OFFSET_CENTS {
        bail!(
            "该笔重复付款 {} 元与续费牌价 {} 元不符（首购特价单的重复付款请选择申请退款）",
            crate::membership_ops::format_cents(amount_cents),
            crate::membership_ops::format_cents(regular)
        );
    }
    let new_no = format!("TB{}", crate::auth::random_token(12).to_uppercase());
    let overpay = (amount_cents - regular).max(0);
    sqlx::query(
        "INSERT INTO billing_orders (order_no, tenant_id, tier, months, channel, list_price_cents, \
         pay_cents, price_kind, first_purchase, status, idem_key, created_at, expires_at, paid_at, \
         pay_trade_no, price_version, paid_cents, overpay_cents) \
         VALUES (?, ?, ?, ?, ?, ?, ?, 'regular', 0, 'paid', ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&new_no)
    .bind(order.tenant_id)
    .bind(&order.tier)
    .bind(order.months)
    .bind(billing::CHANNEL_ALIPAY)
    .bind(regular)
    .bind(amount_cents)
    .bind(format!("dup-renews:{}:{trade_no}", order.order_no))
    .bind(now)
    .bind(now + billing::ORDER_TTL_SECS)
    .bind(paid_at)
    .bind(&trade_no)
    .bind(billing::PRICE_VERSION)
    .bind(amount_cents)
    .bind(overpay)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO billing_order_payments \
         (order_no, trade_no, amount_cents, kind, payer_account, paid_at, note, created_at) \
         VALUES (?, ?, ?, 'claim', ?, ?, ?, ?)",
    )
    .bind(&new_no)
    .bind(&trade_no)
    .bind(amount_cents)
    .bind(&other_account)
    .bind(paid_at)
    .bind(format!("原订单 {} 重复付款转续费", order.order_no))
    .bind(now)
    .execute(&mut *tx)
    .await?;
    let new_order: Order = sqlx::query_as(&format!(
        "SELECT {ORDER_COLUMNS} FROM billing_orders WHERE order_no = ?"
    ))
    .bind(&new_no)
    .fetch_one(&mut *tx)
    .await?;
    billing::grant_order_purchase(&mut tx, &new_order, paid_at, now).await?;
    sqlx::query(
        "UPDATE payment_events SET outcome = 'matched', order_no = ? \
         WHERE channel = ? AND trade_no = ? AND outcome IN ('unmatched','claimed')",
    )
    .bind(&new_no)
    .bind(billing::CHANNEL_ALIPAY)
    .bind(&trade_no)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE billing_unmatched_transactions \
         SET status = 'linked', linked_order_no = ?, note = ?, resolved_by = ?, updated_at = ? \
         WHERE channel = ? AND id = ? AND status = 'pending'",
    )
    .bind(&new_no)
    .bind(format!("重复付款转续费：续费订单 {new_no}"))
    .bind(format!("user:{}", tenant.0))
    .bind(now)
    .bind(billing::CHANNEL_ALIPAY)
    .bind(candidate_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    audit::record(
        pool,
        Some(tenant),
        "",
        "billing.claim.duplicate_renew",
        &format!(
            "原订单 {order_no} 重复付款 {amount_cents} 分（流水 {trade_no}）转续费订单 {new_no}"
        ),
    )
    .await?;
    if let Err(e) = crate::membership_notify::order_paid(pool, &new_no).await {
        tracing::warn!("写入续费到账通知失败 {new_no}: {e:#}");
    }
    if let Err(e) = crate::membership_downgrade::resume_if_covered(pool, tenant, now).await {
        tracing::warn!("续费结算后恢复暂停任务失败 {new_no}: {e:#}");
    }
    Ok(new_order)
}

/// 补差报价过期后刷新为新的唯一补差金额（与旧报价不同），在补差截止时间前才可刷新。
pub async fn refresh_topup(
    pool: &SqlitePool,
    tenant: TenantId,
    order_no: &str,
    now: i64,
) -> Result<Order> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let order = load_order(&mut tx, tenant.0, order_no).await?;
    if order.status != "partial" {
        bail!("只有部分付款订单可以刷新补差金额");
    }
    let deadline = order
        .partial_deadline
        .unwrap_or(order.created_at + billing::PARTIAL_CLOSE_SECS);
    if now >= deadline {
        bail!("已超过补差截止时间，订单即将关闭并进入退款处理");
    }
    if order.topup_expires_at.unwrap_or(0) > now {
        bail!("补差报价仍在有效期内，请按当前补差金额付款");
    }
    let topup = allocate_topup(
        &mut tx,
        order.pay_cents,
        order.paid_cents,
        order.topup_cents,
        now,
    )
    .await?;
    let expires_at = (now + billing::TOPUP_TTL_SECS).min(deadline);
    let changed = sqlx::query(
        "UPDATE billing_orders SET topup_cents = ?, topup_issued_at = ?, topup_expires_at = ? \
         WHERE order_no = ? AND status = 'partial'",
    )
    .bind(topup)
    .bind(now)
    .bind(expires_at)
    .bind(order_no)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if changed != 1 {
        bail!("订单状态已变更，刷新失败");
    }
    tx.commit().await?;
    audit::record(
        pool,
        Some(tenant),
        "",
        "billing.claim.topup_refresh",
        &format!(
            "订单 {order_no} 刷新补差金额：{} 分 → {topup} 分",
            order.topup_cents
        ),
    )
    .await?;
    let mut conn = pool.acquire().await?;
    load_order(&mut conn, tenant.0, order_no).await
}

/// 订单的支付明细（认领 / 补差 / 手工补齐），管理端查看与审计用。
#[derive(Debug, Clone, sqlx::FromRow, Serialize)]
pub struct PaymentRow {
    pub id: i64,
    pub order_no: String,
    pub trade_no: String,
    pub amount_cents: i64,
    pub kind: String,
    pub payer_account: String,
    pub paid_at: i64,
    pub operator: String,
    pub note: String,
    pub created_at: i64,
    pub released_at: Option<i64>,
}

pub async fn order_payments(pool: &SqlitePool, order_no: &str) -> Result<Vec<PaymentRow>> {
    let rows = sqlx::query_as::<_, PaymentRow>(
        "SELECT id, order_no, trade_no, amount_cents, kind, payer_account, paid_at, \
                operator, note, created_at, released_at \
         FROM billing_order_payments WHERE order_no = ? ORDER BY id ASC",
    )
    .bind(order_no)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}
