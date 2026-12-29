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
    /// 官方云端 AI 每日请求次数（按会员档位）；旧服务端默认 0
    #[serde(default)]
    pub ai_daily_limit: i64,
    /// 已废弃：人工支持不再承诺，保留字段兼容旧服务端返回
    #[serde(default)]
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
/// 到期降级后受影响的一条云端任务。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DowngradeTask {
    pub local_id: String,
    pub name: String,
    pub kind: String,
    pub device_id: Option<i64>,
    pub device_name: String,
    pub enabled: bool,
    pub keep: bool,
    pub paused: bool,
    pub kept: bool,
}

/// 当前会员到期降级状态（`GET /api/app/membership/downgrade`）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DowngradeState {
    pub tier: String,
    pub tier_name: String,
    pub limit_tasks: i64,
    pub cloud_tasks: i64,
    pub will_pause: i64,
    pub paused_now: i64,
    pub over_limit: bool,
    pub current_period_end: Option<i64>,
    /// 到期后回落档位与影响（旧服务端没有这些字段时为默认值）
    pub expiry_tier: String,
    pub expiry_tier_name: String,
    pub expiry_limit_tasks: i64,
    pub expiry_limit_accounts: i64,
    pub expiry_limit_runs: i64,
    pub expiry_will_pause: i64,
    pub expiry_accounts: i64,
    pub expiry_affected_accounts: i64,
    pub tasks: Vec<DowngradeTask>,
}

/// 提交保留项后的结果（`POST /api/app/membership/keep`）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct KeepResult {
    pub ok: bool,
    pub kept: usize,
    pub paused: usize,
    pub state: Option<DowngradeState>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MembershipPeriod {
    pub tier: String,
    pub tier_name: String,
    pub starts_at: i64,
    pub ends_at: i64,
    pub source: String,
    /// 开始时间晚于当前时间（排队待生效）
    pub pending: bool,
}

/// 待生效区间（兑换预览里的队列段，方案 §3.13）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PendingPeriod {
    pub tier: String,
    pub tier_name: String,
    pub starts_at: i64,
    pub ends_at: i64,
    pub source: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MembershipStatus {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trial: Option<Value>,
    pub tier: String,
    pub name: String,
    pub subtitle: String,
    pub status: String,
    pub current_period_end: Option<i64>,
    /// 当前与待生效权益区间（旧服务端无此字段时为空）
    pub periods: Vec<MembershipPeriod>,
    /// 会员权益是否被管理员暂停（旧服务端无此字段时为 false）
    pub suspended: bool,
    /// 被暂停的原档位（如 `plus`）
    pub suspended_tier: Option<String>,
    /// 暂停中的订阅剩余到期时间（恢复后继续生效）
    pub suspended_until: Option<i64>,
    /// 管理员填写的暂停原因
    pub suspended_note: Option<String>,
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
    /// 累计成果（方案 §9.3）：今日云端完成数、累计成功数、托管任务数、连续正常运行天数；
    /// 旧服务端没有此字段时为 None。
    pub achievements: Option<Achievements>,
    /// 注册赠礼（方案 §3.8）：注册时获得的 1 个月 Starter 及其到期时间；没有时为 None。
    pub register_gift: Option<RegisterGift>,
}

/// 会员中心的累计成果（`GET /api/app/membership` 的 `achievements`）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Achievements {
    /// 今日计量窗口内的成功运行数
    pub today_done: i64,
    /// 累计成功运行数
    pub total_success: i64,
    /// 托管任务数（`tasks.executor = 'cloud'`）
    pub hosted_tasks: i64,
    /// 连续正常运行天数（今日未跑时从昨天起数）
    pub streak_days: i64,
    /// 计量时区（决定「今日」与自然日切分）
    pub timezone: String,
}

/// 注册赠礼（`GET /api/app/membership` 的 `register_gift`，以及注册响应的同名字段）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RegisterGift {
    pub granted: bool,
    pub tier: String,
    pub tier_name: String,
    pub tier_subtitle: String,
    pub months: i64,
    pub end_at: i64,
    /// 赠礼对应的订阅当前是否生效
    pub active: bool,
    pub suspended: bool,
}

/// 会员有效期变化明细的一条记录（`GET /api/app/membership/history`）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MembershipEvent {
    pub id: i64,
    pub kind: String,
    /// 用户可读的变动说明（购买会员 / 兑换会员码 / 新用户注册赠送 / 故障补偿 …）
    pub label: String,
    pub tier: String,
    pub tier_name: String,
    pub days: i64,
    pub old_end_at: Option<i64>,
    pub new_end_at: Option<i64>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MembershipHistoryPage {
    pub items: Vec<MembershipEvent>,
}

/// 用户收到的故障补偿记录（`GET /api/app/compensations`）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MyCompensation {
    pub batch_id: i64,
    pub batch_key: String,
    pub incident_title: String,
    pub tier: String,
    pub tier_name: String,
    pub days: i64,
    pub months: i64,
    pub ends_at: i64,
    pub notified_at: i64,
    pub unread: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MyCompensationPage {
    pub items: Vec<MyCompensation>,
    pub now: i64,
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
    #[serde(default)]
    pub ai_daily_limit: i64,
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
    /// pending | partial | paid | expired | cancelled | refunded
    pub status: String,
    pub created_at: i64,
    pub expires_at: i64,
    pub paid_at: Option<i64>,
    pub remaining_seconds: i64,
    /// 已认领/已付累计金额（分，P1）；旧服务端不返回时为 0
    pub paid_cents: i64,
    /// 还差多少（分，P1）
    pub remaining_cents: i64,
    /// 当前待补差金额（分，P1，仅 partial）
    pub topup_cents: i64,
    pub topup_issued_at: Option<i64>,
    pub topup_expires_at: Option<i64>,
    pub topup_remaining_seconds: i64,
    /// 多付金额（分，P1）
    pub overpay_cents: i64,
    pub claim_count: i64,
    /// 误付认领截止时间（P3：过期单为过期后 7 天；已支付单为到账后 7 天）
    pub claim_window_ends_at: i64,
    /// 部分付款补差截止时间（仅 partial 返回，P3-4）
    pub partial_deadline: Option<i64>,
    /// 距补差截止的剩余秒数（仅 partial，P3-4）
    pub partial_remaining_seconds: i64,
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
    /// 本次兑换权益开始生效的时间（排队时为队列末端；旧服务端为 0）
    pub start_at: i64,
    pub new_period_end: i64,
    /// 兑换后待生效的区间列表（含本次段；旧服务端为空）
    pub pending_periods: Vec<PendingPeriod>,
    pub already_redeemed: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct NoticeMark {
    pub ok: bool,
    pub changed: bool,
    pub unread: i64,
}

/// 用户申诉 / 退款申请（`/api/app/billing/appeals`）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Appeal {
    pub id: i64,
    /// not_credited | refund_request
    pub kind: String,
    pub order_no: String,
    pub trade_no: String,
    pub paid_at: String,
    pub reason: String,
    /// 退款申请是否在 7 天未使用窗口内
    pub eligible: bool,
    /// pending | resolved | rejected
    pub status: String,
    pub admin_note: String,
    pub refund_no: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub resolved_at: i64,
}

/// 订单退款资格预检结果。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RefundEligibility {
    pub eligible: bool,
    pub reason: String,
}

fn parse<T: serde::de::DeserializeOwned>(v: Value, what: &str) -> Result<T, String> {
    serde_json::from_value(v).map_err(|e| format!("{what}响应不正确: {e}"))
}

/// 提交申诉的入参（空字段由服务端按类型校验）。
pub struct AppealInput {
    pub kind: String,
    pub order_no: String,
    pub trade_no: String,
    pub paid_at: String,
    pub reason: String,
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

    pub fn app_membership_history(&self) -> Result<MembershipHistoryPage, String> {
        let v = self.get("/api/app/membership/history")?;
        parse(v, "有效期明细")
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

    /// 扫描指定订单可认领的误付流水（下单后 60 分钟内）。
    pub fn app_claim_scan(&self, order_no: &str) -> Result<serde_json::Value, String> {
        self.post(
            &format!(
                "/api/app/billing/orders/{}/claim/scan",
                super::path_segment(order_no)
            ),
            &json!({}),
        )
    }

    /// 认领一笔误付流水：金额足够直接结算，否则订单转 partial 并返回补差金额。
    /// `candidate_id` 为扫描返回的候选 id，`credential` 为用户填写的完整交易号或后 8 位。
    pub fn app_claim_payment(
        &self,
        order_no: &str,
        candidate_id: i64,
        credential: &str,
    ) -> Result<BillingOrder, String> {
        let v = self.post(
            &format!(
                "/api/app/billing/orders/{}/claim",
                super::path_segment(order_no)
            ),
            &json!({"candidate_id": candidate_id, "trade_no": credential}),
        )?;
        parse(v, "订单")
    }

    /// 重复付款处理（P3-3）：`action` 为 `renew`（转同档续费）或 `refund`（登记待退款）。
    pub fn app_claim_duplicate(
        &self,
        order_no: &str,
        candidate_id: i64,
        credential: &str,
        action: &str,
    ) -> Result<BillingOrder, String> {
        let v = self.post(
            &format!(
                "/api/app/billing/orders/{}/duplicate",
                super::path_segment(order_no)
            ),
            &json!({"candidate_id": candidate_id, "trade_no": credential, "action": action}),
        )?;
        parse(v, "订单")
    }

    /// 补差报价过期后刷新补差金额。
    pub fn app_refresh_topup(&self, order_no: &str) -> Result<BillingOrder, String> {
        let v = self.post(
            &format!(
                "/api/app/billing/orders/{}/topup",
                super::path_segment(order_no)
            ),
            &json!({}),
        )?;
        parse(v, "订单")
    }

    pub fn app_redeem_preview(&self, code: &str) -> Result<RedeemPreview, String> {
        let v = self.post("/api/app/membership/redeem/preview", &json!({"code": code}))?;
        parse(v, "兑换预览")
    }

    pub fn app_redeem(&self, code: &str) -> Result<RedeemPreview, String> {
        let v = self.post("/api/app/membership/redeem", &json!({"code": code}))?;
        parse(v, "兑换结果")
    }

    pub fn app_downgrade(&self) -> Result<DowngradeState, String> {
        let v = self.get("/api/app/membership/downgrade")?;
        parse(v, "到期降级状态")
    }

    pub fn app_membership_keep(&self, local_ids: &[String]) -> Result<KeepResult, String> {
        let v = self.post("/api/app/membership/keep", &json!({"local_ids": local_ids}))?;
        parse(v, "提交保留项")
    }

    pub fn app_appeals(&self) -> Result<Vec<Appeal>, String> {
        let v = self.get("/api/app/billing/appeals")?;
        parse(
            v.get("appeals").cloned().unwrap_or(Value::Array(vec![])),
            "申诉列表",
        )
    }

    pub fn app_submit_appeal(&self, input: &AppealInput) -> Result<Appeal, String> {
        let v = self.post(
            "/api/app/billing/appeals",
            &json!({
                "kind": input.kind,
                "order_no": input.order_no,
                "trade_no": input.trade_no,
                "paid_at": input.paid_at,
                "reason": input.reason,
            }),
        )?;
        parse(v.get("appeal").cloned().unwrap_or(Value::Null), "提交申诉")
    }

    pub fn app_refund_eligibility(&self, order_no: &str) -> Result<RefundEligibility, String> {
        let encoded =
            percent_encoding::utf8_percent_encode(order_no, percent_encoding::NON_ALPHANUMERIC)
                .to_string();
        let v = self.get(&format!(
            "/api/app/billing/refund-eligibility?order_no={encoded}"
        ))?;
        parse(v, "退款资格")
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

    // ---------- 推荐奖励（方案 §3.11） ----------

    pub fn app_referrals(&self) -> Result<Value, String> {
        self.get("/api/app/referrals")
    }

    pub fn app_referral_code(&self) -> Result<Value, String> {
        self.post("/api/app/referrals/code", &json!({}))
    }

    pub fn app_referral_appeal(&self, note: &str) -> Result<Value, String> {
        self.post("/api/app/referrals/appeal", &json!({"note": note}))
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
        self.admin_create_code_batch(tier, months, days, count, expires_at, note, "", 0, 365)
    }

    /// 生成兑换码批次（方案 §3.13）：支持指定用户、每人次数与每人累计天数上限。
    #[allow(clippy::too_many_arguments)]
    pub fn admin_create_code_batch(
        &self,
        tier: &str,
        months: i64,
        days: i64,
        count: u32,
        expires_at: i64,
        note: &str,
        allowed_email: &str,
        per_user_limit: i64,
        user_days_cap: i64,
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
                "allowed_email": allowed_email,
                "per_user_limit": per_user_limit,
                "user_days_cap": user_days_cap,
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

    pub fn admin_code_batches(&self) -> Result<Value, String> {
        self.get("/api/app/admin/membership/code-batches")
    }

    pub fn admin_code_batch_detail(&self, id: i64) -> Result<Value, String> {
        self.get(&format!("/api/app/admin/membership/code-batches/{id}"))
    }

    pub fn admin_disable_code_batch(&self, id: i64, note: &str) -> Result<Value, String> {
        self.post(
            &format!("/api/app/admin/membership/code-batches/{id}/disable"),
            &json!({"note": note}),
        )
    }

    /// 权益计算观察模式只读汇总（方案 §11 第一阶段）
    pub fn admin_shadow_diffs(&self, days: i64) -> Result<Value, String> {
        self.get(&format!(
            "/api/app/admin/membership/shadow-diffs?days={days}"
        ))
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

    pub fn admin_trial_policy(&self, policy: Option<Value>) -> Result<Value, String> {
        let path = "/api/app/admin/membership/trial";
        match policy {
            Some(p) => self.post(path, &p),
            None => self.get(path),
        }
    }

    pub fn admin_set_membership(&self, enabled: bool) -> Result<Value, String> {
        self.post(
            "/api/app/admin/membership/settings",
            &json!({"enabled": enabled}),
        )
    }

    /// 管理员暂停 / 恢复单个会员权益（方案 §5.1 / §10）：必须填原因。
    pub fn admin_set_membership_suspend(
        &self,
        tenant_id: i64,
        suspended: bool,
        note: &str,
    ) -> Result<Value, String> {
        self.post(
            "/api/app/admin/membership/suspend",
            &json!({"tenant_id": tenant_id, "suspended": suspended, "note": note}),
        )
    }

    pub fn admin_set_usage_timezone(&self, timezone: &str) -> Result<Value, String> {
        self.post(
            "/api/app/admin/membership/usage-timezone",
            &json!({"timezone": timezone}),
        )
    }

    pub fn admin_daily_close(&self) -> Result<Value, String> {
        self.get("/api/app/admin/billing/daily-close")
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

    pub fn admin_reopen_unmatched(
        &self,
        id: i64,
        email: &str,
        tier: &str,
        months: i64,
        note: &str,
    ) -> Result<Value, String> {
        self.post(
            &format!("/api/app/admin/billing/unmatched/{id}/reopen"),
            &json!({"email": email, "tier": tier, "months": months, "note": note}),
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

    /// 管理端：查看订单的认领/补差支付明细（P1）。
    pub fn admin_order_payments(&self, order_no: &str) -> Result<Value, String> {
        self.get(&format!(
            "/api/app/admin/billing/orders/{}/payments",
            super::path_segment(order_no)
        ))
    }

    /// 管理端：关闭部分付款订单并释放认领流水（P1）。
    pub fn admin_close_partial(&self, order_no: &str, note: &str) -> Result<Value, String> {
        self.post(
            &format!(
                "/api/app/admin/billing/orders/{}/close-partial",
                super::path_segment(order_no)
            ),
            &json!({"note": note}),
        )
    }

    /// 管理端：人工确认补齐部分付款订单（P1）。
    pub fn admin_settle_partial(
        &self,
        order_no: &str,
        trade_no: &str,
        note: &str,
    ) -> Result<Value, String> {
        self.post(
            &format!(
                "/api/app/admin/billing/orders/{}/settle-partial",
                super::path_segment(order_no)
            ),
            &json!({"trade_no": trade_no, "note": note}),
        )
    }

    /// 管理端：一键撤销认领（退款 + 停订阅 / 回退订单，P1）。
    pub fn admin_revoke_claim(&self, order_no: &str, note: &str) -> Result<Value, String> {
        self.post(
            &format!(
                "/api/app/admin/billing/orders/{}/revoke-claim",
                super::path_segment(order_no)
            ),
            &json!({"note": note}),
        )
    }

    /// 管理端：退款任务列表（P3-5/6），`status` 为空返回全部。
    pub fn admin_refunds(&self, status: &str) -> Result<Value, String> {
        let trimmed = status.trim();
        if trimmed.is_empty() {
            return self.get("/api/app/admin/billing/refunds");
        }
        let encoded =
            percent_encoding::utf8_percent_encode(trimmed, percent_encoding::NON_ALPHANUMERIC)
                .to_string();
        self.get(&format!("/api/app/admin/billing/refunds?status={encoded}"))
    }

    /// 管理端：完成一笔待打款退款任务（线下转账后登记）。
    pub fn admin_complete_refund(
        &self,
        refund_no: &str,
        channel_refund_no: &str,
        note: &str,
    ) -> Result<Value, String> {
        self.post(
            &format!(
                "/api/app/admin/billing/refunds/{}/complete",
                super::path_segment(refund_no)
            ),
            &json!({"channel_refund_no": channel_refund_no, "note": note}),
        )
    }

    /// 管理端：运营任务队列（P3-6），`status` 为空返回全部。
    pub fn admin_tasks(&self, status: &str) -> Result<Value, String> {
        let trimmed = status.trim();
        if trimmed.is_empty() {
            return self.get("/api/app/admin/billing/tasks");
        }
        let encoded =
            percent_encoding::utf8_percent_encode(trimmed, percent_encoding::NON_ALPHANUMERIC)
                .to_string();
        self.get(&format!("/api/app/admin/billing/tasks?status={encoded}"))
    }

    /// 管理端：手工标记运营任务已处理。
    pub fn admin_done_task(&self, id: i64, note: &str) -> Result<Value, String> {
        self.post(
            &format!("/api/app/admin/billing/tasks/{id}/done"),
            &json!({"note": note}),
        )
    }

    /// 管理端：支付健康指标。
    pub fn admin_billing_metrics(&self) -> Result<Value, String> {
        self.get("/api/app/admin/billing/metrics")
    }

    pub fn admin_appeals(&self, status: &str) -> Result<Value, String> {
        let trimmed = status.trim();
        if trimmed.is_empty() {
            return self.get("/api/app/admin/billing/appeals");
        }
        let encoded =
            percent_encoding::utf8_percent_encode(trimmed, percent_encoding::NON_ALPHANUMERIC)
                .to_string();
        self.get(&format!("/api/app/admin/billing/appeals?status={encoded}"))
    }

    pub fn admin_approve_appeal(
        &self,
        id: i64,
        order_no: &str,
        amount_cents: i64,
        channel_refund_no: &str,
        note: &str,
    ) -> Result<Value, String> {
        self.post(
            &format!("/api/app/admin/billing/appeals/{id}/approve"),
            &json!({
                "order_no": order_no,
                "amount_cents": amount_cents,
                "channel_refund_no": channel_refund_no,
                "note": note,
            }),
        )
    }

    pub fn admin_reject_appeal(&self, id: i64, note: &str) -> Result<Value, String> {
        self.post(
            &format!("/api/app/admin/billing/appeals/{id}/reject"),
            &json!({"note": note}),
        )
    }
    pub fn admin_referrals(&self) -> Result<Value, String> {
        self.get("/api/app/admin/referrals")
    }

    pub fn admin_set_referral_rule(
        &self,
        monthly_limit: i64,
        reward_days: i64,
    ) -> Result<Value, String> {
        self.post(
            "/api/app/admin/referrals/rule",
            &json!({"monthly_limit": monthly_limit, "reward_days": reward_days}),
        )
    }

    pub fn admin_revoke_referral(&self, id: i64, note: &str) -> Result<Value, String> {
        self.post(
            &format!("/api/app/admin/referrals/{id}/revoke"),
            &json!({"note": note}),
        )
    }

    pub fn admin_flag_referral(
        &self,
        tenant_id: i64,
        flagged: bool,
        reason: &str,
    ) -> Result<Value, String> {
        let path = if flagged {
            "/api/app/admin/referrals/flag"
        } else {
            "/api/app/admin/referrals/unflag"
        };
        self.post(path, &json!({"tenant_id": tenant_id, "reason": reason}))
    }

    // ---------- 系统故障补偿（方案 §3.12） ----------

    pub fn admin_incidents(&self) -> Result<Value, String> {
        self.get("/api/app/admin/service-incidents")
    }

    pub fn admin_create_incident(&self, body: &Value) -> Result<Value, String> {
        self.post("/api/app/admin/service-incidents", body)
    }

    pub fn admin_update_incident(&self, id: i64, body: &Value) -> Result<Value, String> {
        self.post(
            &format!("/api/app/admin/service-incidents/{id}/update"),
            body,
        )
    }

    pub fn admin_incident_candidates(&self, body: &Value) -> Result<Value, String> {
        self.post("/api/app/admin/service-incidents/candidates", body)
    }

    pub fn admin_create_incident_batch(&self, body: &Value) -> Result<Value, String> {
        self.post("/api/app/admin/service-incidents/batches", body)
    }

    pub fn admin_incident_batch(&self, id: i64) -> Result<Value, String> {
        self.get(&format!("/api/app/admin/service-incidents/batches/{id}"))
    }

    pub fn admin_run_incident_batch(&self, id: i64, confirm: bool) -> Result<Value, String> {
        self.post(
            &format!("/api/app/admin/service-incidents/batches/{id}/run"),
            &json!({"confirm": confirm}),
        )
    }

    pub fn admin_retry_incident_batch(&self, id: i64) -> Result<Value, String> {
        self.post(
            &format!("/api/app/admin/service-incidents/batches/{id}/retry"),
            &json!({}),
        )
    }

    pub fn admin_export_incident_batch(&self, id: i64) -> Result<Value, String> {
        self.get(&format!(
            "/api/app/admin/service-incidents/batches/{id}/export"
        ))
    }

    pub fn admin_compensate_user(&self, body: &Value) -> Result<Value, String> {
        self.post("/api/app/admin/service-incidents/compensate", body)
    }

    pub fn my_compensations(&self) -> Result<MyCompensationPage, String> {
        let v = self.get("/api/app/compensations")?;
        parse(v, "补偿记录")
    }
}
