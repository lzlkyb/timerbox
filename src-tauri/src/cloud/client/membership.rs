//! 会员与订单接口：套餐、会员状态、订单、兑换码、站内通知，以及管理端会员运营接口。
//!
//! 全部只带当前账号的会话令牌，权限与数据归属由云端核对；这里只负责发请求与
//! 解析 JSON，不做任何本地计费或权益判断。

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::CloudClient;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Entitlements {
    pub cloud_tasks: i64,
    pub cloud_accounts: i64,
    pub devices: i64,
    pub daily_cloud_runs: i64,
    pub log_retention_days: i64,
    pub webhook: bool,
    pub batch_create: bool,
    pub support_hours: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DailyRuns {
    pub used: i64,
    pub limit: i64,
    pub timezone: String,
    pub reset_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    pub cloud_tasks: i64,
    pub cloud_accounts: i64,
    pub devices: i64,
    pub daily_cloud_runs: DailyRuns,
}

/// `GET /api/app/membership` 与 `/api/app/dashboard.membership` 同形。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MembershipStatus {
    pub tier: String,
    pub name: String,
    pub subtitle: String,
    pub status: String,
    pub current_period_end: Option<i64>,
    pub subscription_tier: Option<String>,
    pub subscription_source: Option<String>,
    pub subscription_source_ref: Option<String>,
    pub first_purchase_used: bool,
    pub auto_renew: bool,
    pub membership_enabled: bool,
    /// 支付宝个人收款码图片（data URL）；云端没配时为 None
    pub alipay_qr: Option<String>,
    pub entitlements: Entitlements,
    pub usage: Usage,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PlanPeriod {
    pub months: i64,
    pub price_cents: i64,
    pub first_price_cents: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MembershipPlan {
    pub tier: String,
    pub name: String,
    pub subtitle: String,
    pub monthly_price_cents: i64,
    pub max_tasks: i64,
    pub max_accounts: i64,
    pub max_devices: i64,
    pub daily_runs: i64,
    pub log_retention_days: i64,
    pub webhook: bool,
    pub batch_create: bool,
    pub support_hours: i64,
    pub sort_order: i64,
    pub periods: Vec<PlanPeriod>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BillingOrder {
    pub order_no: String,
    pub tier: String,
    pub tier_name: String,
    pub tier_subtitle: String,
    pub months: i64,
    pub channel: String,
    pub list_price_cents: i64,
    pub pay_cents: i64,
    /// first | regular
    pub price_kind: String,
    /// pending | paid | expired | cancelled | refunded
    pub status: String,
    pub created_at: i64,
    pub expires_at: i64,
    pub paid_at: Option<i64>,
    pub remaining_seconds: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Notice {
    pub id: i64,
    pub kind: String,
    pub title: String,
    pub body: String,
    pub created_at: i64,
    pub read_at: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NoticePage {
    pub notices: Vec<Notice>,
    pub unread: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RedeemPreview {
    pub tier: String,
    pub name: String,
    pub subtitle: String,
    pub months: i64,
    pub days: i64,
    pub add_days: i64,
    pub current_period_end: Option<i64>,
    pub new_period_end: i64,
    pub already_redeemed: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NoticeMark {
    pub ok: bool,
    pub changed: bool,
    pub unread: i64,
}

fn parse<T: serde::de::DeserializeOwned>(v: Value, what: &str) -> Result<T, String> {
    serde_json::from_value(v).map_err(|e| format!("{what}响应不正确: {e}"))
}

impl CloudClient {
    // ---------- 用户侧 ----------

    pub fn app_membership_plans(&self) -> Result<Vec<MembershipPlan>, String> {
        let v = self.get("/api/app/membership/plans")?;
        let plans = parse::<Vec<MembershipPlan>>(
            v.get("plans").cloned().unwrap_or(Value::Array(vec![])),
            "套餐列表",
        )?;
        Ok(plans)
    }

    pub fn app_membership(&self) -> Result<MembershipStatus, String> {
        let v = self.get("/api/app/membership")?;
        parse(v, "会员状态")
    }

    pub fn app_create_order(
        &self,
        tier: &str,
        months: i64,
        idem_key: &str,
    ) -> Result<BillingOrder, String> {
        let v = self.post(
            "/api/app/billing/orders",
            &json!({"tier": tier, "months": months, "idem_key": idem_key}),
        )?;
        parse(v, "订单")
    }

    pub fn app_orders(&self) -> Result<Vec<BillingOrder>, String> {
        let v = self.get("/api/app/billing/orders")?;
        parse(
            v.get("orders").cloned().unwrap_or(Value::Array(vec![])),
            "订单列表",
        )
    }

    pub fn app_order(&self, order_no: &str) -> Result<BillingOrder, String> {
        let v = self.get(&format!(
            "/api/app/billing/orders/{}",
            super::path_segment(order_no)
        ))?;
        parse(v, "订单")
    }

    pub fn app_cancel_order(&self, order_no: &str) -> Result<(), String> {
        self.post(
            &format!(
                "/api/app/billing/orders/{}/cancel",
                super::path_segment(order_no)
            ),
            &json!({}),
        )?;
        Ok(())
    }

    pub fn app_redeem_preview(&self, code: &str) -> Result<RedeemPreview, String> {
        let v = self.post("/api/app/membership/redeem/preview", &json!({"code": code}))?;
        parse(v, "兑换预览")
    }

    pub fn app_redeem(&self, code: &str) -> Result<RedeemPreview, String> {
        let v = self.post("/api/app/membership/redeem", &json!({"code": code}))?;
        parse(v, "兑换结果")
    }

    pub fn app_notices(&self) -> Result<NoticePage, String> {
        let v = self.get("/api/app/notices")?;
        parse(v, "通知列表")
    }

    pub fn app_mark_notice_read(&self, id: i64) -> Result<NoticeMark, String> {
        let v = self.post(&format!("/api/app/notices/{id}/read"), &json!({}))?;
        parse(v, "标记已读")
    }

    pub fn app_read_all_notices(&self) -> Result<NoticeMark, String> {
        let v = self.post("/api/app/notices/read-all", &json!({}))?;
        parse(v, "标记全部已读")
    }

    // ---------- 管理端 ----------

    pub fn admin_membership_codes(
        &self,
        tier: &str,
        months: i64,
        days: i64,
        count: u32,
        expires_at: i64,
        note: &str,
    ) -> Result<Value, String> {
        self.post(
            "/api/app/admin/membership/codes",
            &json!({
                "tier": tier,
                "months": months,
                "days": days,
                "count": count,
                "expires_at": expires_at,
                "note": note,
            }),
        )
    }

    pub fn admin_membership_code_list(&self) -> Result<Value, String> {
        self.get("/api/app/admin/membership/codes")
    }

    pub fn admin_disable_code(&self, id: &str) -> Result<Value, String> {
        self.post(
            "/api/app/admin/membership/codes/disable",
            &json!({"id": id}),
        )
    }

    pub fn admin_grant_batch(
        &self,
        batch_key: &str,
        tier: &str,
        months: i64,
        days: i64,
        tenant_ids: &[i64],
        reason: &str,
    ) -> Result<Value, String> {
        self.post(
            "/api/app/admin/membership/grants",
            &json!({
                "batch_key": batch_key,
                "tier": tier,
                "months": months,
                "days": days,
                "tenant_ids": tenant_ids,
                "reason": reason,
            }),
        )
    }

    pub fn admin_launch_gift(&self, dry_run: bool) -> Result<Value, String> {
        self.post(
            "/api/app/admin/membership/launch-gift",
            &json!({"dry_run": dry_run}),
        )
    }

    pub fn admin_set_membership(&self, enabled: bool) -> Result<Value, String> {
        self.post(
            "/api/app/admin/membership/settings",
            &json!({"enabled": enabled}),
        )
    }

    pub fn admin_billing_orders(&self, query: &str) -> Result<Value, String> {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return self.get("/api/app/admin/billing/orders");
        }
        // 过滤在服务端做（邮箱/订单号/状态）
        let encoded =
            percent_encoding::utf8_percent_encode(trimmed, percent_encoding::NON_ALPHANUMERIC)
                .to_string();
        self.get(&format!("/api/app/admin/billing/orders?q={encoded}"))
    }

    pub fn admin_unmatched(&self) -> Result<Value, String> {
        self.get("/api/app/admin/billing/unmatched")
    }

    pub fn admin_link_unmatched(
        &self,
        id: i64,
        order_no: &str,
        note: &str,
    ) -> Result<Value, String> {
        self.post(
            &format!("/api/app/admin/billing/unmatched/{id}/link"),
            &json!({"order_no": order_no, "note": note}),
        )
    }

    pub fn admin_ignore_unmatched(&self, id: i64, note: &str) -> Result<Value, String> {
        self.post(
            &format!("/api/app/admin/billing/unmatched/{id}/ignore"),
            &json!({"note": note}),
        )
    }

    pub fn admin_record_refund(
        &self,
        order_no: &str,
        amount_cents: i64,
        channel_refund_no: &str,
        note: &str,
    ) -> Result<Value, String> {
        self.post(
            &format!(
                "/api/app/admin/billing/orders/{}/refund",
                super::path_segment(order_no)
            ),
            &json!({
                "amount_cents": amount_cents,
                "channel_refund_no": channel_refund_no,
                "note": note,
            }),
        )
    }
}
