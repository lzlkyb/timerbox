//! 云端管理员命令：桌面端读写管理信息的唯一出口。
//!
//! 权限判定完全在云端：这里只带当前账号的会话令牌，每次请求由服务端重新核对
//! `is_admin`，桌面端不缓存任何管理权限状态。

use tauri::{Manager, State};

use crate::app_state::AppState;
use crate::cloud::client::{AdminInvite, AdminOverview, AdminRotate, CloudClient};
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
pub async fn get_cloud_admin_overview(state: State<'_, AppState>) -> Result<AdminOverview, String> {
    run(state, "读取管理信息", |c| c.admin_overview()).await
}

#[tauri::command]
pub async fn create_cloud_invite(state: State<'_, AppState>) -> Result<AdminInvite, String> {
    run(state, "生成邀请码", |c| c.admin_create_invite()).await
}

#[tauri::command]
pub async fn set_cloud_tenant_status(
    state: State<'_, AppState>,
    tenant_id: i64,
    status: String,
) -> Result<(), String> {
    run(state, "更新租户状态", move |c| {
        c.admin_set_tenant_status(tenant_id, &status)
    })
    .await
}

#[tauri::command]
pub async fn set_cloud_registration(
    state: State<'_, AppState>,
    mode: String,
) -> Result<(), String> {
    run(state, "修改注册方式", move |c| {
        c.admin_set_registration(&mode)
    })
    .await
}

#[tauri::command]
pub async fn set_cloud_site_limit(
    state: State<'_, AppState>,
    site: String,
    daily_cap: Option<i64>,
    status: String,
) -> Result<(), String> {
    run(state, "保存站点配额", move |c| {
        c.admin_set_site(&site, daily_cap, &status)
    })
    .await
}

#[tauri::command]
pub async fn rotate_cloud_keys(state: State<'_, AppState>) -> Result<AdminRotate, String> {
    run(state, "轮换密钥", |c| c.admin_rotate_keys()).await
}

/// 管理员给普通用户改密（`set`）或生成一次性临时密码（`reset`）。
/// 临时密码只在本次返回值里出现，不写日志也不写审计。
#[tauri::command]
pub async fn set_cloud_user_password(
    state: State<'_, AppState>,
    tenant_id: i64,
    mode: String,
    password: String,
) -> Result<Option<String>, String> {
    run(state, "重置用户密码", move |c| {
        c.admin_set_user_password(tenant_id, &mode, &password)
    })
    .await
}

/// 管理员修改自己的密码。服务端会吊销该账号全部会话，本地也清掉会话并回到登录页。
#[tauri::command]
pub async fn change_cloud_admin_password(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    old_password: String,
    new_password: String,
) -> Result<super::CloudView, String> {
    let data_dir = state.data_dir.clone();
    let st = tauri::async_runtime::spawn_blocking(
        move || -> Result<crate::cloud::store::CloudState, String> {
            let mut st = store::load(&data_dir);
            if st.account_token.is_empty() {
                return Err("请先登录云端账号".into());
            }
            let client = CloudClient::new(&st.server_origin(), &st.account_token)?;
            client.admin_change_own_password(&old_password, &new_password)?;
            st.account_token.clear();
            st.account_email.clear();
            st.account_is_admin = false;
            store::save(&data_dir, &st).map_err(|e| format!("保存会话状态失败: {e}"))?;
            Ok(st)
        },
    )
    .await
    .map_err(|e| format!("修改密码失败: {e}"))??;
    let state = app.state::<AppState>();
    Ok(super::cloud_cmds::view(
        &st,
        &super::cloud_cmds::cfg_of(&state),
    ))
}
