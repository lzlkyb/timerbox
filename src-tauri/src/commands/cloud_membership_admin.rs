//! 管理员会员运营命令：兑换码、发放批次、首发赠送、订单 / 待认领 / 退款、会员开关。
//!
//! 权限完全在云端：这里只带当前会话令牌，服务端每次按 `is_admin` 校验（与 `cloud_admin.rs` 同构）。

use tauri::State;

use crate::app_state::AppState;
use crate::cloud::client::CloudClient;
use crate::cloud::store;

async fn run<F>(
    state: State<'_, AppState>,
    label: &'static str,
    op: F,
) -> Result<serde_json::Value, String>
where
    F: FnOnce(&CloudClient) -> Result<serde_json::Value, String> + Send + 'static,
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
pub async fn admin_create_membership_codes(
    state: State<'_, AppState>,
    tier: String,
    months: i64,
    days: i64,
    count: u32,
    expires_at: i64,
    note: String,
) -> Result<serde_json::Value, String> {
    run(state, "生成兑换码", move |c| {
        c.admin_membership_codes(&tier, months, days, count, expires_at, &note)
    })
    .await
}

#[tauri::command]
pub async fn admin_list_membership_codes(
    state: State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    run(state, "读取兑换码", |c| c.admin_membership_code_list()).await
}

#[tauri::command]
pub async fn admin_disable_membership_code(
    state: State<'_, AppState>,
    id: String,
) -> Result<serde_json::Value, String> {
    run(state, "停用兑换码", move |c| c.admin_disable_code(&id)).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn admin_create_code_batch(
    state: State<'_, AppState>,
    tier: String,
    months: i64,
    days: i64,
    count: u32,
    expires_at: i64,
    note: String,
    allowed_email: String,
    per_user_limit: i64,
    user_days_cap: i64,
) -> Result<serde_json::Value, String> {
    run(state, "生成兑换码批次", move |c| {
        c.admin_create_code_batch(
            &tier,
            months,
            days,
            count,
            expires_at,
            &note,
            &allowed_email,
            per_user_limit,
            user_days_cap,
        )
    })
    .await
}

#[tauri::command]
pub async fn admin_list_code_batches(
    state: State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    run(state, "读取兑换码批次", |c| c.admin_code_batches()).await
}

#[tauri::command]
pub async fn admin_code_batch_detail(
    state: State<'_, AppState>,
    id: i64,
) -> Result<serde_json::Value, String> {
    run(state, "读取批次详情", move |c| {
        c.admin_code_batch_detail(id)
    })
    .await
}

#[tauri::command]
pub async fn admin_disable_code_batch(
    state: State<'_, AppState>,
    id: i64,
    note: String,
) -> Result<serde_json::Value, String> {
    run(state, "停用兑换码批次", move |c| {
        c.admin_disable_code_batch(id, &note)
    })
    .await
}

#[tauri::command]
pub async fn admin_list_shadow_diffs(
    state: State<'_, AppState>,
    days: Option<i64>,
) -> Result<serde_json::Value, String> {
    let days = days.unwrap_or(14);
    run(state, "读取观察模式差异", move |c| {
        c.admin_shadow_diffs(days)
    })
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn admin_grant_membership_batch(
    state: State<'_, AppState>,
    batch_key: String,
    tier: String,
    months: i64,
    days: i64,
    tenant_ids: Vec<i64>,
    reason: String,
) -> Result<serde_json::Value, String> {
    run(state, "批量发放会员", move |c| {
        c.admin_grant_batch(&batch_key, &tier, months, days, &tenant_ids, &reason)
    })
    .await
}

#[tauri::command]
pub async fn admin_run_launch_gift(
    state: State<'_, AppState>,
    dry_run: bool,
) -> Result<serde_json::Value, String> {
    run(state, "首发赠送", move |c| c.admin_launch_gift(dry_run)).await
}

#[tauri::command]
pub async fn admin_trial_policy(
    state: State<'_, AppState>,
    policy: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    run(state, "体验与转化", move |c| {
        c.admin_trial_policy(policy)
    })
    .await
}

#[tauri::command]
pub async fn admin_set_membership_enabled(
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<serde_json::Value, String> {
    run(state, "修改会员开关", move |c| {
        c.admin_set_membership(enabled)
    })
    .await
}

#[tauri::command]
pub async fn admin_set_membership_suspend(
    state: State<'_, AppState>,
    tenant_id: i64,
    suspended: bool,
    note: String,
) -> Result<serde_json::Value, String> {
    run(state, "暂停/恢复会员权益", move |c| {
        c.admin_set_membership_suspend(tenant_id, suspended, &note)
    })
    .await
}

#[tauri::command]
pub async fn admin_set_usage_timezone(
    state: State<'_, AppState>,
    timezone: String,
) -> Result<serde_json::Value, String> {
    run(state, "修改计量时区", move |c| {
        c.admin_set_usage_timezone(&timezone)
    })
    .await
}

#[tauri::command]
pub async fn admin_list_daily_close(
    state: State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    run(state, "读取日终对账记录", |c| c.admin_daily_close()).await
}

#[tauri::command]
pub async fn admin_list_billing_orders(
    state: State<'_, AppState>,
    query: Option<String>,
) -> Result<serde_json::Value, String> {
    let query = query.unwrap_or_default();
    run(state, "读取订单", move |c| {
        c.admin_billing_orders(&query)
    })
    .await
}

#[tauri::command]
pub async fn admin_list_unmatched(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    run(state, "读取待认领流水", |c| c.admin_unmatched()).await
}

#[tauri::command]
pub async fn admin_link_unmatched(
    state: State<'_, AppState>,
    id: i64,
    order_no: String,
    note: String,
) -> Result<serde_json::Value, String> {
    run(state, "关联待认领流水", move |c| {
        c.admin_link_unmatched(id, &order_no, &note)
    })
    .await
}

#[tauri::command]
pub async fn admin_reopen_unmatched(
    state: State<'_, AppState>,
    id: i64,
    email: String,
    tier: String,
    months: i64,
    note: String,
) -> Result<serde_json::Value, String> {
    run(state, "补开已支付订单", move |c| {
        c.admin_reopen_unmatched(id, &email, &tier, months, &note)
    })
    .await
}

#[tauri::command]
pub async fn admin_ignore_unmatched(
    state: State<'_, AppState>,
    id: i64,
    note: String,
) -> Result<serde_json::Value, String> {
    run(state, "忽略待认领流水", move |c| {
        c.admin_ignore_unmatched(id, &note)
    })
    .await
}

#[tauri::command]
pub async fn admin_list_billing_appeals(
    state: State<'_, AppState>,
    status: Option<String>,
) -> Result<serde_json::Value, String> {
    let status = status.unwrap_or_default();
    run(state, "读取申诉列表", move |c| {
        c.admin_appeals(&status)
    })
    .await
}

#[tauri::command]
pub async fn admin_approve_billing_appeal(
    state: State<'_, AppState>,
    id: i64,
    order_no: Option<String>,
    amount_cents: Option<i64>,
    channel_refund_no: Option<String>,
    note: String,
) -> Result<serde_json::Value, String> {
    let order_no = order_no.unwrap_or_default();
    let amount_cents = amount_cents.unwrap_or(0);
    let channel_refund_no = channel_refund_no.unwrap_or_default();
    run(state, "处理申诉", move |c| {
        c.admin_approve_appeal(id, &order_no, amount_cents, &channel_refund_no, &note)
    })
    .await
}

#[tauri::command]
pub async fn admin_reject_billing_appeal(
    state: State<'_, AppState>,
    id: i64,
    note: String,
) -> Result<serde_json::Value, String> {
    run(state, "驳回申诉", move |c| {
        c.admin_reject_appeal(id, &note)
    })
    .await
}

/// 管理端：订单认领/补差支付明细（P1）。
#[tauri::command]
pub async fn admin_order_payments(
    state: State<'_, AppState>,
    order_no: String,
) -> Result<serde_json::Value, String> {
    run(state, "读取支付明细", move |c| {
        c.admin_order_payments(&order_no)
    })
    .await
}

#[tauri::command]
pub async fn admin_close_partial_order(
    state: State<'_, AppState>,
    order_no: String,
    note: String,
) -> Result<serde_json::Value, String> {
    run(state, "关闭部分付款订单", move |c| {
        c.admin_close_partial(&order_no, &note)
    })
    .await
}

#[tauri::command]
pub async fn admin_settle_partial_order(
    state: State<'_, AppState>,
    order_no: String,
    trade_no: String,
    note: String,
) -> Result<serde_json::Value, String> {
    run(state, "人工补齐部分付款", move |c| {
        c.admin_settle_partial(&order_no, &trade_no, &note)
    })
    .await
}

#[tauri::command]
pub async fn admin_revoke_claim_order(
    state: State<'_, AppState>,
    order_no: String,
    note: String,
) -> Result<serde_json::Value, String> {
    run(state, "撤销认领", move |c| {
        c.admin_revoke_claim(&order_no, &note)
    })
    .await
}

#[tauri::command]
pub async fn admin_record_refund(
    state: State<'_, AppState>,
    order_no: String,
    amount_cents: i64,
    channel_refund_no: String,
    note: String,
) -> Result<serde_json::Value, String> {
    run(state, "登记退款", move |c| {
        c.admin_record_refund(&order_no, amount_cents, &channel_refund_no, &note)
    })
    .await
}

/// 管理端：退款任务列表（P3-5/6）。
#[tauri::command]
pub async fn admin_list_refunds(
    state: State<'_, AppState>,
    status: Option<String>,
) -> Result<serde_json::Value, String> {
    let status = status.unwrap_or_default();
    run(state, "读取退款任务", move |c| {
        c.admin_refunds(&status)
    })
    .await
}

/// 管理端：完成一笔待打款退款任务。
#[tauri::command]
pub async fn admin_complete_refund(
    state: State<'_, AppState>,
    refund_no: String,
    channel_refund_no: String,
    note: String,
) -> Result<serde_json::Value, String> {
    run(state, "完成退款任务", move |c| {
        c.admin_complete_refund(&refund_no, &channel_refund_no, &note)
    })
    .await
}

/// 管理端：运营任务队列（P3-6）。
#[tauri::command]
pub async fn admin_list_billing_tasks(
    state: State<'_, AppState>,
    status: Option<String>,
) -> Result<serde_json::Value, String> {
    let status = status.unwrap_or_default();
    run(state, "读取运营任务", move |c| c.admin_tasks(&status)).await
}

/// 管理端：手工标记运营任务已处理。
#[tauri::command]
pub async fn admin_done_billing_task(
    state: State<'_, AppState>,
    id: i64,
    note: String,
) -> Result<serde_json::Value, String> {
    run(state, "处理运营任务", move |c| {
        c.admin_done_task(id, &note)
    })
    .await
}

/// 管理端：支付健康指标。
#[tauri::command]
pub async fn admin_billing_metrics(
    state: State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    run(state, "读取支付指标", |c| c.admin_billing_metrics()).await
}

/// 管理端：推荐运营视图（统计、规则、关系、风控名单）。
#[tauri::command]
pub async fn admin_list_referrals(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    run(state, "读取推荐运营", |c| c.admin_referrals()).await
}

/// 管理端：调整推荐规则（每月上限与奖励天数，只影响之后新建立的推荐关系）。
#[tauri::command]
pub async fn admin_set_referral_rule(
    state: State<'_, AppState>,
    monthly_limit: i64,
    reward_days: i64,
) -> Result<serde_json::Value, String> {
    run(state, "修改推荐规则", move |c| {
        c.admin_set_referral_rule(monthly_limit, reward_days)
    })
    .await
}

/// 管理端：撤销某条推荐关系的奖励并限制邀请人参与。
#[tauri::command]
pub async fn admin_revoke_referral(
    state: State<'_, AppState>,
    id: i64,
    note: String,
) -> Result<serde_json::Value, String> {
    run(state, "撤销推荐奖励", move |c| {
        c.admin_revoke_referral(id, &note)
    })
    .await
}

/// 管理端：限制/解除某账号参与推荐活动。
#[tauri::command]
pub async fn admin_flag_referral(
    state: State<'_, AppState>,
    tenant_id: i64,
    flagged: bool,
    reason: String,
) -> Result<serde_json::Value, String> {
    run(state, "设置推荐风控", move |c| {
        c.admin_flag_referral(tenant_id, flagged, &reason)
    })
    .await
}

/// 管理端：故障事件与补偿批次概览。
#[tauri::command]
pub async fn admin_list_incidents(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    run(state, "读取故障事件", |c| c.admin_incidents()).await
}

/// 管理端：创建故障事件。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn admin_create_incident(
    state: State<'_, AppState>,
    title: String,
    scope: String,
    started_at: i64,
    ended_at: i64,
    root_cause: String,
    recovery_note: String,
    owner: String,
    public_note: String,
    internal_note: String,
) -> Result<serde_json::Value, String> {
    run(state, "创建故障事件", move |c| {
        c.admin_create_incident(&serde_json::json!({
            "title": title,
            "scope": scope,
            "started_at": started_at,
            "ended_at": ended_at,
            "root_cause": root_cause,
            "recovery_note": recovery_note,
            "owner": owner,
            "public_note": public_note,
            "internal_note": internal_note,
        }))
    })
    .await
}

/// 管理端：更新/恢复/关闭故障事件。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn admin_update_incident(
    state: State<'_, AppState>,
    id: i64,
    ended_at: Option<i64>,
    status: Option<String>,
    root_cause: Option<String>,
    recovery_note: Option<String>,
    owner: Option<String>,
    public_note: Option<String>,
    internal_note: Option<String>,
    close: Option<bool>,
) -> Result<serde_json::Value, String> {
    run(state, "更新故障事件", move |c| {
        c.admin_update_incident(
            id,
            &serde_json::json!({
                "ended_at": ended_at,
                "status": status,
                "root_cause": root_cause,
                "recovery_note": recovery_note,
                "owner": owner,
                "public_note": public_note,
                "internal_note": internal_note,
                "close": close.unwrap_or(false),
            }),
        )
    })
    .await
}

/// 管理端：受影响用户候选名单预览（不落库）。
#[tauri::command]
pub async fn admin_incident_candidates(
    state: State<'_, AppState>,
    started_at: i64,
    ended_at: i64,
    include: Vec<String>,
    tenant_ids: Vec<i64>,
) -> Result<serde_json::Value, String> {
    run(state, "预览受影响用户", move |c| {
        c.admin_incident_candidates(&serde_json::json!({
            "started_at": started_at,
            "ended_at": ended_at,
            "include": include,
            "tenant_ids": tenant_ids,
        }))
    })
    .await
}

/// 管理端：创建补偿批次（不发放）。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn admin_create_incident_batch(
    state: State<'_, AppState>,
    incident_id: i64,
    tier: String,
    days: i64,
    months: i64,
    scope: String,
    public_note: String,
    reason: String,
    tenant_ids: Vec<i64>,
) -> Result<serde_json::Value, String> {
    run(state, "创建补偿批次", move |c| {
        c.admin_create_incident_batch(&serde_json::json!({
            "incident_id": incident_id,
            "tier": tier,
            "days": days,
            "months": months,
            "scope": scope,
            "public_note": public_note,
            "reason": reason,
            "tenant_ids": tenant_ids,
            "policy_version": "v1",
        }))
    })
    .await
}

/// 管理端：批次明细（名单、失败原因、通知/未读）。
#[tauri::command]
pub async fn admin_incident_batch(
    state: State<'_, AppState>,
    id: i64,
) -> Result<serde_json::Value, String> {
    run(state, "读取补偿批次", move |c| {
        c.admin_incident_batch(id)
    })
    .await
}

/// 管理端：发放补偿批次（大范围/高金额需 confirm=true）。
#[tauri::command]
pub async fn admin_run_incident_batch(
    state: State<'_, AppState>,
    id: i64,
    confirm: bool,
) -> Result<serde_json::Value, String> {
    run(state, "发放故障补偿", move |c| {
        c.admin_run_incident_batch(id, confirm)
    })
    .await
}

/// 管理端：只重试批次里的失败项。
#[tauri::command]
pub async fn admin_retry_incident_batch(
    state: State<'_, AppState>,
    id: i64,
) -> Result<serde_json::Value, String> {
    run(state, "重试补偿失败项", move |c| {
        c.admin_retry_incident_batch(id)
    })
    .await
}

/// 管理端：导出批次结果 CSV。
#[tauri::command]
pub async fn admin_export_incident_batch(
    state: State<'_, AppState>,
    id: i64,
) -> Result<serde_json::Value, String> {
    run(state, "导出补偿结果", move |c| {
        c.admin_export_incident_batch(id)
    })
    .await
}

/// 管理端：单用户手工补偿（必须原因 + 故障事件或客服工单）。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn admin_compensate_user(
    state: State<'_, AppState>,
    tenant_id: i64,
    tier: String,
    days: i64,
    months: i64,
    reason: String,
    incident_id: Option<i64>,
    ticket: String,
    public_note: String,
) -> Result<serde_json::Value, String> {
    run(state, "单用户补偿", move |c| {
        c.admin_compensate_user(&serde_json::json!({
            "tenant_id": tenant_id,
            "tier": tier,
            "days": days,
            "months": months,
            "reason": reason,
            "incident_id": incident_id,
            "ticket": ticket,
            "public_note": public_note,
        }))
    })
    .await
}
