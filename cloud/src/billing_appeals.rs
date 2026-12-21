//! 用户申诉与退款申请（方案 §6.3 / §6.5）。
//!
//! - 「已付款但未到账」：用户可填支付宝交易号与付款时间，管理员核对流水后人工关联或忽略；
//! - 「退款申请」：7 天内未产生云端执行的已支付订单可申请人工退款，全额退；
//!   超窗或已使用的订单仍可提交（走人工特批），提交结果会标明是否符合自助条件。
//!
//! 所有动作只记事实与状态迁移，不直接改订单/权益：通过申诉时仍走
//! [`crate::membership_ops::record_refund`] 或管理员人工关联，保证结算事务只有一处。

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

use crate::models::TenantId;

/// 退款窗口：购买后 7 天（方案 §6.5）。
pub const REFUND_WINDOW_SECS: i64 = 7 * 86_400;

/// 同一租户 24 小时内最多提交的申诉条数（防刷，人为限制）。
pub const MAX_APPEALS_PER_DAY: i64 = 10;

#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow)]
pub struct Appeal {
    pub id: i64,
    pub kind: String,
    pub order_no: String,
    pub trade_no: String,
    pub paid_at: String,
    pub reason: String,
    pub eligible: bool,
    pub status: String,
    pub admin_note: String,
    pub refund_no: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub resolved_at: i64,
}

/// 用户提交申诉的入参。
pub struct NewAppeal<'a> {
    pub kind: &'a str,
    pub order_no: &'a str,
    pub trade_no: &'a str,
    pub paid_at: &'a str,
    pub reason: &'a str,
}

const SELECT: &str = "SELECT id, kind, order_no, trade_no, paid_at, reason, eligible, status, \
                      admin_note, refund_no, created_at, updated_at, resolved_at FROM billing_appeals";

/// 退款资格：已支付、购买后 7 天内，且该订单自支付以来没有产生任何云端执行
/// （`cloud_jobs` 按租户与创建时间统计，`handoff` 交接不算执行）。
pub async fn refund_eligibility(
    pool: &SqlitePool,
    tenant: TenantId,
    order_no: &str,
    now: i64,
) -> Result<(bool, String)> {
    #[derive(sqlx::FromRow)]
    struct Row {
        status: String,
        paid_at: Option<i64>,
    }
    let row: Option<Row> = sqlx::query_as(
        "SELECT status, paid_at FROM billing_orders WHERE tenant_id = ? AND order_no = ?",
    )
    .bind(tenant.0)
    .bind(order_no)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        return Ok((false, "订单不存在".into()));
    };
    if row.status == "refunded" {
        return Ok((false, "该订单已退款".into()));
    }
    if row.status != "paid" {
        return Ok((false, "只有已支付订单可以申请退款".into()));
    }
    let Some(paid_at) = row.paid_at else {
        return Ok((false, "订单缺少支付时间".into()));
    };
    if now - paid_at > REFUND_WINDOW_SECS {
        return Ok((false, "已超过 7 天退款窗口，可提交人工特批".into()));
    }
    let used: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM cloud_jobs WHERE tenant_id = ? AND created_at >= ? AND trigger <> 'handoff'",
    )
    .bind(tenant.0)
    .bind(paid_at)
    .fetch_one(pool)
    .await?;
    if used > 0 {
        return Ok((false, "购买后已产生云端执行，不支持退款".into()));
    }
    Ok((true, "7 天内未使用，符合全额退款条件".into()))
}

/// 提交申诉。返回新建的记录；输入不合法直接报错。
pub async fn submit(
    pool: &SqlitePool,
    tenant: TenantId,
    input: NewAppeal<'_>,
    now: i64,
) -> Result<Appeal> {
    let kind = input.kind.trim();
    if !matches!(kind, "not_credited" | "refund_request") {
        bail!("不支持的申诉类型");
    }
    let order_no = input.order_no.trim().to_uppercase();
    let trade_no = input.trade_no.trim();
    let paid_at = input.paid_at.trim();
    let reason = input.reason.trim();
    if order_no.len() > 64 || trade_no.len() > 128 || paid_at.len() > 64 {
        bail!("填写内容过长");
    }
    if reason.chars().count() > 500 {
        bail!("说明最多 500 字");
    }
    if kind == "not_credited" && order_no.is_empty() && trade_no.is_empty() && paid_at.is_empty() {
        bail!("请至少填写订单号、支付宝交易号或付款时间中的一项，方便核对流水");
    }
    if kind == "refund_request" && order_no.is_empty() {
        bail!("请选择要申请退款的订单");
    }
    if !order_no.is_empty() {
        // 归属校验：只能对自己的订单申诉
        let owns: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM billing_orders WHERE tenant_id = ? AND order_no = ?",
        )
        .bind(tenant.0)
        .bind(&order_no)
        .fetch_one(pool)
        .await?;
        if owns == 0 {
            bail!("订单不存在或不属于当前账号");
        }
    }
    let recent: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM billing_appeals WHERE tenant_id = ? AND created_at >= ?",
    )
    .bind(tenant.0)
    .bind(now - 86_400)
    .fetch_one(pool)
    .await?;
    if recent >= MAX_APPEALS_PER_DAY {
        bail!("24 小时内最多提交 {MAX_APPEALS_PER_DAY} 条申诉，请等待处理");
    }
    let (eligible, why) = if kind == "refund_request" {
        refund_eligibility(pool, tenant, &order_no, now).await?
    } else {
        (false, String::new())
    };
    let _ = why;
    let res = sqlx::query(
        "INSERT INTO billing_appeals (tenant_id, kind, order_no, trade_no, paid_at, reason, eligible, status, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, 'pending', ?, ?)",
    )
    .bind(tenant.0)
    .bind(kind)
    .bind(&order_no)
    .bind(trade_no)
    .bind(paid_at)
    .bind(reason)
    .bind(eligible as i64)
    .bind(now)
    .bind(now)
    .execute(pool)
    .await?;
    let id = res.last_insert_rowid();
    crate::audit::record(
        pool,
        Some(tenant),
        "user",
        "billing.appeal.submit",
        &format!("{kind} #{id} 订单={order_no}"),
    )
    .await?;
    get(pool, tenant, id).await
}

/// 我的申诉列表（最近的在前）。
pub async fn list_for_tenant(
    pool: &SqlitePool,
    tenant: TenantId,
    limit: i64,
) -> Result<Vec<Appeal>> {
    let rows = sqlx::query_as::<_, Appeal>(&format!(
        "{SELECT} WHERE tenant_id = ? ORDER BY created_at DESC, id DESC LIMIT ?"
    ))
    .bind(tenant.0)
    .bind(limit.clamp(1, 100))
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

async fn get(pool: &SqlitePool, tenant: TenantId, id: i64) -> Result<Appeal> {
    let row = sqlx::query_as::<_, Appeal>(&format!("{SELECT} WHERE tenant_id = ? AND id = ?"))
        .bind(tenant.0)
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| anyhow::anyhow!("申诉不存在"))?;
    Ok(row)
}

/// 管理端申诉列表：可按状态过滤。
pub async fn admin_list(
    pool: &SqlitePool,
    status: &str,
    limit: i64,
) -> Result<Vec<serde_json::Value>> {
    #[derive(sqlx::FromRow)]
    struct Row {
        id: i64,
        tenant_id: i64,
        email: String,
        kind: String,
        order_no: String,
        trade_no: String,
        paid_at: String,
        reason: String,
        eligible: bool,
        status: String,
        admin_note: String,
        refund_no: String,
        created_at: i64,
        updated_at: i64,
        resolved_at: i64,
    }
    let st = status.trim();
    let rows = sqlx::query_as::<_, Row>(
        "SELECT a.id, a.tenant_id, t.email, a.kind, a.order_no, a.trade_no, a.paid_at, a.reason, \
                a.eligible, a.status, a.admin_note, a.refund_no, a.created_at, a.updated_at, a.resolved_at \
         FROM billing_appeals a JOIN tenants t ON t.id = a.tenant_id \
         WHERE ? = '' OR a.status = ? \
         ORDER BY CASE a.status WHEN 'pending' THEN 0 ELSE 1 END, a.created_at DESC, a.id DESC LIMIT ?",
    )
    .bind(st)
    .bind(st)
    .bind(limit.clamp(1, 200))
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            serde_json::json!({
                "id": r.id,
                "tenant_id": r.tenant_id,
                "email": r.email,
                "kind": r.kind,
                "order_no": r.order_no,
                "trade_no": r.trade_no,
                "paid_at": r.paid_at,
                "reason": r.reason,
                "eligible": r.eligible,
                "status": r.status,
                "admin_note": r.admin_note,
                "refund_no": r.refund_no,
                "created_at": r.created_at,
                "updated_at": r.updated_at,
                "resolved_at": r.resolved_at,
            })
        })
        .collect())
}

/// 通过申诉：退款申请走 [`record_refund`]（全额），付款申诉走人工关联到给定订单。
/// P0-5：付款申诉走直接补结算时，必须提供管理员核对过的支付宝交易号（`trade_no`，
/// 为空时回退到申诉里用户填写的交易号），没有交易号一律拒绝。
/// 必须在调用方已确认管理员身份后调用。
#[allow(clippy::too_many_arguments)]
pub async fn resolve_approve(
    pool: &SqlitePool,
    operator: &str,
    id: i64,
    order_no: &str,
    amount_cents: i64,
    channel_refund_no: &str,
    trade_no: &str,
    note: &str,
    now: i64,
) -> Result<Appeal> {
    if note.trim().is_empty() {
        bail!("处理申诉必须填写说明");
    }
    #[derive(sqlx::FromRow)]
    struct Row {
        tenant_id: i64,
        kind: String,
        order_no: String,
        status: String,
    }
    let row: Option<Row> = sqlx::query_as(
        "SELECT tenant_id, kind, order_no, status FROM billing_appeals WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        bail!("申诉不存在");
    };
    if row.status != "pending" {
        bail!("该申诉已处理过");
    }
    let tenant = TenantId(row.tenant_id);
    let target_order = if row.kind == "refund_request" {
        if !row.order_no.is_empty() {
            row.order_no.clone()
        } else {
            order_no.trim().to_uppercase()
        }
    } else {
        order_no.trim().to_uppercase()
    };
    if target_order.is_empty() {
        bail!("请填写关联的订单号");
    }
    let owns: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM billing_orders WHERE tenant_id = ? AND order_no = ?",
    )
    .bind(row.tenant_id)
    .bind(&target_order)
    .fetch_one(pool)
    .await?;
    if owns == 0 {
        bail!("目标订单不存在或不属于申诉人");
    }
    let mut refund_no = String::new();
    if row.kind == "refund_request" {
        // 全额退款：金额由服务端按订单实付（含认领/补差多付）取，不接受手填
        let paid: Option<(i64, i64)> = sqlx::query_as(
            "SELECT paid_cents, pay_cents FROM billing_orders WHERE order_no = ? AND status = 'paid'",
        )
        .bind(&target_order)
        .fetch_optional(pool)
        .await?;
        let Some((paid_cents, pay_cents)) = paid else {
            bail!("订单不是已支付状态，无法退款");
        };
        let refundable = paid_cents.max(pay_cents);
        let amount = if amount_cents > 0 && amount_cents <= refundable {
            amount_cents
        } else {
            refundable
        };
        refund_no = crate::membership_ops::record_refund(
            pool,
            operator,
            &target_order,
            amount,
            channel_refund_no.trim(),
            &format!("退款申诉 #{id}：{note}"),
        )
        .await?;
    } else {
        // 付款申诉：统一以管理员核对后传入的交易号为准（为空才回退申诉里用户填写的）
        let appeal_trade: String =
            sqlx::query_scalar("SELECT trade_no FROM billing_appeals WHERE id = ?")
                .bind(id)
                .fetch_one(pool)
                .await?;
        let trade = if trade_no.trim().is_empty() {
            appeal_trade.trim().to_string()
        } else {
            trade_no.trim().to_string()
        };
        if trade.is_empty() {
            bail!("付款申诉必须提供核对过的支付宝交易号");
        }
        let unmatched: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM billing_unmatched_transactions \
             WHERE channel = ? AND trade_no = ? AND status = 'pending'",
        )
        .bind(crate::billing::CHANNEL_ALIPAY)
        .bind(&trade)
        .fetch_optional(pool)
        .await?;
        if let Some(uid) = unmatched {
            crate::membership_ops::link_unmatched(
                pool,
                operator,
                uid,
                &target_order,
                &format!("付款申诉 #{id}：{note}"),
            )
            .await?;
        } else {
            // 没有待认领流水可关联：按核对后的交易号在账务记录内核对后直接补结算
            crate::membership_ops::settle_appeal_order(
                pool,
                operator,
                &target_order,
                &trade,
                &format!("付款申诉 #{id}：{note}"),
            )
            .await?;
        }
    }
    sqlx::query(
        "UPDATE billing_appeals SET status = 'resolved', admin_note = ?, refund_no = ?, handled_by = ?, \
         resolved_at = ?, updated_at = ? WHERE id = ? AND status = 'pending'",
    )
    .bind(note.trim())
    .bind(&refund_no)
    .bind(operator)
    .bind(now)
    .bind(now)
    .bind(id)
    .execute(pool)
    .await?;
    crate::audit::record(
        pool,
        Some(tenant),
        operator,
        "billing.appeal.approve",
        &format!("申诉 #{id}（{}）通过：订单 {target_order} {note}", row.kind),
    )
    .await?;
    let (title, body) = if row.kind == "refund_request" {
        (
            "退款申请已通过".to_string(),
            format!(
                "申诉 #{id} 的退款申请已通过，订单 {target_order} 的退款已登记{}，款项按线下转账退回。{note}",
                if refund_no.is_empty() {
                    String::new()
                } else {
                    format!("（退款单 {refund_no}）")
                }
            ),
        )
    } else {
        (
            "付款申诉已核对到账".to_string(),
            format!("申诉 #{id} 已核对并补入订单 {target_order}，会员权益已到账。{note}"),
        )
    };
    let _ = crate::notices::create(
        pool,
        row.tenant_id,
        "billing",
        &format!("appeal:{id}:resolved"),
        &title,
        &body,
        now,
    )
    .await;
    get(pool, tenant, id).await
}

/// 驳回申诉：写说明并通知，不改订单与权益。
pub async fn resolve_reject(
    pool: &SqlitePool,
    operator: &str,
    id: i64,
    note: &str,
    now: i64,
) -> Result<Appeal> {
    if note.trim().is_empty() {
        bail!("驳回申诉必须填写说明");
    }
    #[derive(sqlx::FromRow)]
    struct Row {
        tenant_id: i64,
        kind: String,
        status: String,
    }
    let row: Option<Row> =
        sqlx::query_as("SELECT tenant_id, kind, status FROM billing_appeals WHERE id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    let Some(row) = row else {
        bail!("申诉不存在");
    };
    if row.status != "pending" {
        bail!("该申诉已处理过");
    }
    sqlx::query(
        "UPDATE billing_appeals SET status = 'rejected', admin_note = ?, handled_by = ?, \
         resolved_at = ?, updated_at = ? WHERE id = ? AND status = 'pending'",
    )
    .bind(note.trim())
    .bind(operator)
    .bind(now)
    .bind(now)
    .bind(id)
    .execute(pool)
    .await?;
    crate::audit::record(
        pool,
        Some(TenantId(row.tenant_id)),
        operator,
        "billing.appeal.reject",
        &format!("申诉 #{id}（{}）驳回：{note}", row.kind),
    )
    .await?;
    let _ = crate::notices::create(
        pool,
        row.tenant_id,
        "billing",
        &format!("appeal:{id}:rejected"),
        "申诉需要补充信息",
        &format!("申诉 #{id} 暂未通过：{note}。如仍有疑问，可在云端中心订单记录里补充交易号或付款时间后再次提交。"),
        now,
    )
    .await;
    get(pool, TenantId(row.tenant_id), id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db;
    use crate::membership::Tier;
    use chrono::Utc;

    async fn setup() -> (tempfile::TempDir, SqlitePool, TenantId) {
        let dir = tempfile::tempdir().unwrap();
        let pool = db::connect(&dir.path().join("a.db")).await.unwrap();
        let id = crate::auth::create_tenant(&pool, "a@example.com", "password-123", false)
            .await
            .unwrap();
        (dir, pool, id)
    }

    async fn paid_order(pool: &SqlitePool, tenant: TenantId, no: &str, now: i64) -> i64 {
        let o = crate::billing::create_order(pool, tenant, Tier::Starter, 1, no, now - 100)
            .await
            .unwrap();
        let txn = crate::billing::BillTxn {
            account_log_id: format!("log-{no}"),
            alipay_order_no: format!("T{no}"),
            merchant_order_no: String::new(),
            trans_amount: format!("{}.{:02}", o.pay_cents / 100, o.pay_cents % 100),
            trans_dt: format!("{}:00", crate::bjtime::fmt_short(now)),
            direction: "收入".into(),
            other_account: "me@example.com".into(),
            type_tag: "交易".into(),
        };
        crate::billing::process_transaction(pool, &txn, now)
            .await
            .unwrap();
        o.pay_cents
    }

    #[tokio::test]
    async fn submit_appeal_and_approve_refund_within_window() {
        let (_d, pool, t) = setup().await;
        let now = Utc::now().timestamp();
        let amount = paid_order(&pool, t, "k1", now).await;
        assert!(amount > 0);
        let a = submit(
            &pool,
            t,
            NewAppeal {
                kind: "refund_request",
                order_no: "NOT-OWN",
                trade_no: "",
                paid_at: "",
                reason: "不想要了",
            },
            now,
        )
        .await;
        assert!(a.is_err(), "别人的订单不能申诉");

        let o: String = sqlx::query_scalar(
            "SELECT order_no FROM billing_orders WHERE tenant_id = ? ORDER BY created_at DESC LIMIT 1",
        )
        .bind(t.0)
        .fetch_one(&pool)
        .await
        .unwrap();
        let a = submit(
            &pool,
            t,
            NewAppeal {
                kind: "refund_request",
                order_no: &o,
                trade_no: "",
                paid_at: "",
                reason: "拍错了",
            },
            now,
        )
        .await
        .unwrap();
        assert!(a.eligible, "7 天内未使用应标记可退");
        let err = resolve_approve(&pool, "admin", a.id, "", 0, "", "", "", now + 1).await;
        assert!(err.is_err(), "必须填写说明");
        let done = resolve_approve(&pool, "admin", a.id, "", 0, "", "", "核对未使用", now + 2)
            .await
            .unwrap();
        assert_eq!(done.status, "resolved");
        assert!(!done.refund_no.is_empty());
        let status: String =
            sqlx::query_scalar("SELECT status FROM billing_orders WHERE order_no = ?")
                .bind(&o)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "refunded");
        let unread: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM user_notices WHERE tenant_id = ? AND kind = 'billing' AND read_at IS NULL",
        )
        .bind(t.0)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(unread >= 1, "处理结果要通知用户");
    }

    #[tokio::test]
    async fn not_credited_appeal_requires_contact_and_reject_keeps_order() {
        let (_d, pool, t) = setup().await;
        let now = Utc::now().timestamp();
        let err = submit(
            &pool,
            t,
            NewAppeal {
                kind: "not_credited",
                order_no: "",
                trade_no: "",
                paid_at: "",
                reason: "没到账",
            },
            now,
        )
        .await;
        assert!(err.is_err());
        let a = submit(
            &pool,
            t,
            NewAppeal {
                kind: "not_credited",
                order_no: "",
                trade_no: "2026122022001",
                paid_at: "2026-12-20 10:00",
                reason: "已付款未到账",
            },
            now,
        )
        .await
        .unwrap();
        assert_eq!(a.status, "pending");
        let rej = resolve_reject(&pool, "admin", a.id, "流水查无此笔", now + 1)
            .await
            .unwrap();
        assert_eq!(rej.status, "rejected");
        let again = resolve_reject(&pool, "admin", a.id, "重复", now + 2).await;
        assert!(again.is_err());
        let list = list_for_tenant(&pool, t, 10).await.unwrap();
        assert_eq!(list.len(), 1);
        let pending = submit(
            &pool,
            t,
            NewAppeal {
                kind: "not_credited",
                order_no: "",
                trade_no: "T1",
                paid_at: "",
                reason: "",
            },
            now + 3,
        )
        .await
        .unwrap();
        let list = admin_list(&pool, "pending", 10).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["id"], pending.id);
    }
}
