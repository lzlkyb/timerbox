//! 会员中心命令：套餐、会员状态、订单、兑换码与站内通知（桌面端「云端中心」用）。
//!
//! 权限与归属都由云端判定：这里只带当前登录会话令牌发请求，不做本地计费。

use tauri::State;

use crate::app_state::AppState;
use crate::cloud::client::{
    Appeal, AppealInput, BillingOrder, CloudClient, DowngradeState, KeepResult,
    MembershipHistoryPage, MembershipPlan, MembershipStatus, MyCompensationPage, NoticeMark,
    NoticePage, QuotaError, RedeemPreview, RefundEligibility,
};
use crate::cloud::store;

async fn run<T, F>(state: State<'_, AppState>, label: &'static str, op: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&CloudClient) -> Result<T, String> + Send + 'static,
{
    let st = store::load(&state.data_dir);
    if st.account_token.is_empty() {
        return Err("请先登录云端账号".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let client = CloudClient::new(&st.server_origin(), &st.account_token)?;
        op(&client)
    })
    .await
    .map_err(|e| format!("{label}失败: {e}"))?
}

#[tauri::command]
pub async fn get_membership_plans(
    state: State<'_, AppState>,
) -> Result<Vec<MembershipPlan>, String> {
    run(state, "读取套餐", |c| c.app_membership_plans()).await
}

#[tauri::command]
pub async fn get_membership_status(state: State<'_, AppState>) -> Result<MembershipStatus, String> {
    run(state, "读取会员状态", |c| c.app_membership()).await
}

/// 会员有效期变化明细（方案 §9.3）：购买、兑换、赠送、补偿、调整等权益流水，供通知记录查看。
#[tauri::command]
pub async fn get_membership_history(
    state: State<'_, AppState>,
) -> Result<MembershipHistoryPage, String> {
    run(state, "读取有效期明细", |c| {
        c.app_membership_history()
    })
    .await
}

#[tauri::command]
pub async fn create_membership_order(
    state: State<'_, AppState>,
    tier: String,
    months: i64,
    idem_key: String,
) -> Result<BillingOrder, String> {
    run(state, "创建订单", move |c| {
        c.app_create_order(&tier, months, &idem_key)
    })
    .await
}

#[tauri::command]
pub async fn list_membership_orders(
    state: State<'_, AppState>,
) -> Result<Vec<BillingOrder>, String> {
    run(state, "读取订单", |c| c.app_orders()).await
}

#[tauri::command]
pub async fn get_membership_order(
    state: State<'_, AppState>,
    order_no: String,
) -> Result<BillingOrder, String> {
    run(state, "查询订单", move |c| c.app_order(&order_no)).await
}

#[tauri::command]
pub async fn cancel_membership_order(
    state: State<'_, AppState>,
    order_no: String,
) -> Result<(), String> {
    run(state, "关闭订单", move |c| {
        c.app_cancel_order(&order_no)
    })
    .await
}

/// 扫描订单可认领的误付流水（P1）。
#[tauri::command]
pub async fn scan_membership_order_claims(
    state: State<'_, AppState>,
    order_no: String,
) -> Result<serde_json::Value, String> {
    run(state, "查询误付流水", move |c| {
        c.app_claim_scan(&order_no)
    })
    .await
}

/// 认领一笔误付流水（P3：候选 id + 用户手填完整交易号或后 8 位）。
#[tauri::command]
pub async fn claim_membership_order_payment(
    state: State<'_, AppState>,
    order_no: String,
    candidate_id: i64,
    trade_no: String,
) -> Result<BillingOrder, String> {
    run(state, "认领误付流水", move |c| {
        c.app_claim_payment(&order_no, candidate_id, &trade_no)
    })
    .await
}

/// 重复付款处理（P3-3）：转同档续费或申请退款。
#[tauri::command]
pub async fn claim_membership_order_duplicate(
    state: State<'_, AppState>,
    order_no: String,
    candidate_id: i64,
    trade_no: String,
    action: String,
) -> Result<BillingOrder, String> {
    run(state, "处理重复付款", move |c| {
        c.app_claim_duplicate(&order_no, candidate_id, &trade_no, &action)
    })
    .await
}

/// 刷新补差金额（P1）。
#[tauri::command]
pub async fn refresh_membership_topup(
    state: State<'_, AppState>,
    order_no: String,
) -> Result<BillingOrder, String> {
    run(state, "刷新补差金额", move |c| {
        c.app_refresh_topup(&order_no)
    })
    .await
}

#[tauri::command]
pub async fn preview_redeem_code(
    state: State<'_, AppState>,
    code: String,
) -> Result<RedeemPreview, String> {
    run(state, "校验兑换码", move |c| {
        c.app_redeem_preview(&code)
    })
    .await
}

#[tauri::command]
pub async fn redeem_membership_code(
    state: State<'_, AppState>,
    code: String,
) -> Result<RedeemPreview, String> {
    run(state, "兑换会员码", move |c| c.app_redeem(&code)).await
}

/// 试推一次当前快照：返回结构化配额错误（`code/used/limit/required_tier`），
/// 没超限或不是配额错误返回 None。
///
/// 用于桌面端把任务切到云端前预检套餐名额（方案 §9.2）：超额时给出
/// 「管理名额 / 升级会员 / 继续本地执行」的引导，而不是只弹一句报错。
#[tauri::command]
pub async fn check_cloud_quota(state: State<'_, AppState>) -> Result<Option<QuotaError>, String> {
    let data_dir = state.data_dir.clone();
    let cfg = {
        let guard = state.config.lock().unwrap_or_else(|e| e.into_inner());
        guard.clone()
    };
    tauri::async_runtime::spawn_blocking(move || {
        let st = store::load(&data_dir);
        if !st.paired() {
            return Ok(None);
        }
        let client = CloudClient::new(&st.server_origin(), &st.token)?;
        let snapshot = crate::cloud::sync::snapshot_with_capability(
            &cfg,
            st.cloud_tasks_only,
            st.supports_zepp_accounts(),
        );
        Ok(client.snapshot_quota_error(&snapshot))
    })
    .await
    .map_err(|e| format!("检查云端套餐名额失败: {e}"))?
}

#[tauri::command]
pub async fn get_membership_downgrade(
    state: State<'_, AppState>,
) -> Result<DowngradeState, String> {
    run(state, "读取到期降级状态", |c| c.app_downgrade()).await
}

#[tauri::command]
pub async fn set_membership_keep(
    state: State<'_, AppState>,
    local_ids: Vec<String>,
) -> Result<KeepResult, String> {
    run(state, "选择保留任务", move |c| {
        c.app_membership_keep(&local_ids)
    })
    .await
}

#[tauri::command]
pub async fn list_billing_appeals(state: State<'_, AppState>) -> Result<Vec<Appeal>, String> {
    run(state, "读取申诉记录", |c| c.app_appeals()).await
}

#[tauri::command]
pub async fn submit_billing_appeal(
    state: State<'_, AppState>,
    kind: String,
    order_no: Option<String>,
    trade_no: Option<String>,
    paid_at: Option<String>,
    reason: Option<String>,
) -> Result<Appeal, String> {
    let input = AppealInput {
        kind,
        order_no: order_no.unwrap_or_default(),
        trade_no: trade_no.unwrap_or_default(),
        paid_at: paid_at.unwrap_or_default(),
        reason: reason.unwrap_or_default(),
    };
    run(state, "提交申诉", move |c| c.app_submit_appeal(&input)).await
}

#[tauri::command]
pub async fn check_refund_eligibility(
    state: State<'_, AppState>,
    order_no: String,
) -> Result<RefundEligibility, String> {
    run(state, "检查退款资格", move |c| {
        c.app_refund_eligibility(&order_no)
    })
    .await
}

#[tauri::command]
pub async fn list_membership_notices(state: State<'_, AppState>) -> Result<NoticePage, String> {
    run(state, "读取通知", |c| c.app_notices()).await
}

#[tauri::command]
pub async fn mark_membership_notice_read(
    state: State<'_, AppState>,
    id: i64,
) -> Result<NoticeMark, String> {
    run(state, "标记通知已读", move |c| {
        c.app_mark_notice_read(id)
    })
    .await
}

#[tauri::command]
pub async fn mark_all_membership_notices_read(
    state: State<'_, AppState>,
) -> Result<NoticeMark, String> {
    run(state, "标记通知已读", |c| c.app_read_all_notices()).await
}

/// 我的推荐页：推荐码/链接、进度统计、规则与关系记录（方案 §3.11）。
#[tauri::command]
pub async fn get_referral_summary(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    run(state, "读取推荐信息", |c| c.app_referrals()).await
}

/// 生成（或读取）自己的推荐码。
#[tauri::command]
pub async fn create_referral_code(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    run(state, "生成推荐码", |c| c.app_referral_code()).await
}

/// 被限制参与推荐活动时提交申诉。
#[tauri::command]
pub async fn appeal_referral(
    state: State<'_, AppState>,
    note: String,
) -> Result<serde_json::Value, String> {
    run(state, "提交推荐申诉", move |c| {
        c.app_referral_appeal(&note)
    })
    .await
}

/// 我收到的故障补偿记录（方案 §3.12）。
#[tauri::command]
pub async fn list_my_compensations(
    state: State<'_, AppState>,
) -> Result<MyCompensationPage, String> {
    run(state, "读取补偿记录", |c| c.my_compensations()).await
}
