//! 会员中心命令：套餐、会员状态、订单、兑换码与站内通知（桌面端「云端中心」用）。
//!
//! 权限与归属都由云端判定：这里只带当前登录会话令牌发请求，不做本地计费。

use tauri::State;

use crate::app_state::AppState;
use crate::cloud::client::{
    BillingOrder, CloudClient, MembershipPlan, MembershipStatus, NoticeMark, NoticePage,
    RedeemPreview,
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
