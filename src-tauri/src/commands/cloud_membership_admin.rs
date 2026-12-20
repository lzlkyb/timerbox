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
