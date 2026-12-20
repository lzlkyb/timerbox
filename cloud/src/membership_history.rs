//! 会员有效期变化明细（方案 §9.3 / §11 第三阶段）：把 `membership_events` 里的
//! 权益变动翻译成用户能看懂的记录，供会员中心的「通知记录」查看。
//!
//! 只返回展示字段（动作、档位、天数、变动前后到期时间、发生时间），不回传内部
//! `reason` 原文与操作人账号。

use anyhow::Result;
use serde_json::{Value, json};
use sqlx::SqlitePool;

use crate::membership::Tier;
use crate::models::TenantId;

/// 把 `membership_events.kind` 与内部 reason 映射为用户可读的变动说明。
pub fn event_label(kind: &str, reason: &str) -> &'static str {
    match kind {
        "purchase" => "购买会员",
        "code" => "兑换会员码",
        "referral" => "邀请奖励",
        "renewal" => "续费回馈",
        "compensation" => "故障补偿",
        "refund" => "退款",
        "expire" => "会员到期",
        "adjust" => "权益调整",
        "migrate" => "历史权益迁移",
        "grant" => {
            if reason.contains("register_gift") {
                "新用户注册赠送"
            } else if reason.contains("launch_gift") {
                "首发赠送（老用户过渡）"
            } else if reason.contains("incident:") {
                "故障补偿"
            } else if reason.contains("manual:") {
                "人工补偿"
            } else {
                "批量赠送"
            }
        }
        _ => "会员变动",
    }
}

/// 某租户最近的有效期变化明细（新到旧）。
pub async fn events_for_tenant(pool: &SqlitePool, tenant: TenantId, limit: i64) -> Result<Value> {
    type EventRow = (
        i64,
        String,
        String,
        i64,
        String,
        Option<i64>,
        Option<i64>,
        i64,
    );
    let rows: Vec<EventRow> = sqlx::query_as(
        "SELECT id, kind, tier, days, reason, old_end_at, new_end_at, created_at \
         FROM membership_events WHERE tenant_id = ? ORDER BY id DESC LIMIT ?",
    )
    .bind(tenant.0)
    .bind(limit.clamp(1, 100))
    .fetch_all(pool)
    .await?;
    let items: Vec<Value> = rows
        .into_iter()
        .map(
            |(id, kind, tier, days, reason, old_end_at, new_end_at, created_at)| {
                json!({
                    "id": id,
                    "kind": kind,
                    "label": event_label(&kind, &reason),
                    "tier": tier,
                    "tier_name": Tier::from_plan(&tier).map(|t| t.display_name()).unwrap_or(""),
                    "days": days,
                    "old_end_at": old_end_at,
                    "new_end_at": new_end_at,
                    "created_at": created_at,
                })
            },
        )
        .collect();
    Ok(json!({"items": items}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_labels_cover_gift_and_compensation_sources() {
        assert_eq!(
            event_label("grant", "grant:register_gift_2026:7"),
            "新用户注册赠送"
        );
        assert_eq!(
            event_label("grant", "grant:launch_gift_2026:7"),
            "首发赠送（老用户过渡）"
        );
        assert_eq!(
            event_label("grant", "grant:incident:1:global:1:7"),
            "故障补偿"
        );
        assert_eq!(event_label("grant", "grant:manual:3::u7"), "人工补偿");
        assert_eq!(event_label("grant", "grant:batch:7"), "批量赠送");
        assert_eq!(event_label("referral", "referral:referral:3"), "邀请奖励");
        assert_eq!(event_label("purchase", "purchase:TB1"), "购买会员");
        assert_eq!(event_label("unknown", ""), "会员变动");
    }
}
