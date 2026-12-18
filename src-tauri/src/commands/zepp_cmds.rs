//! 刷步任务的界面辅助命令：查账号已绑定设备、手动执行前的最小间隔提示。
//!
//! 两者都只读本地配置 / 已有 token 缓存，不写入任务配置。

use serde::Serialize;
use tauri::State;

use crate::app_state::AppState;
use crate::config::TaskSpec;
use crate::zepp::{auth, device};

/// 「指定设备」下拉里的一个选项。
#[derive(Debug, Clone, Serialize)]
pub struct ZeppDeviceView {
    /// 去冒号大写的设备 ID，与云端 `pick_device` 同源
    pub device_id: String,
    pub display_name: String,
    /// 是否当前默认挑选的那一台（device_type==0 的第一台，否则第一台）
    pub is_default: bool,
    /// 任务当前是否就指定了这台
    pub selected: bool,
}

/// 列出刷步任务绑定账号在云端已绑定的设备（供「指定设备」下拉）。
///
/// 优先用缓存 token 查；缓存失效则完整登录一次并把新 token 写回缓存。
/// 这里**不**自动绑定虚拟设备：只是打开下拉看一眼，不该在上游产生绑定动作。
#[tauri::command]
pub fn zepp_list_devices(
    state: State<AppState>,
    task_id: String,
) -> Result<Vec<ZeppDeviceView>, String> {
    let cfg = state
        .config
        .lock()
        .map(|c| c.clone())
        .unwrap_or_else(|e| e.into_inner().clone());
    let Some(task) = cfg.tasks.iter().find(|t| t.id == task_id) else {
        return Err("任务不存在（可能已删除）".into());
    };
    let TaskSpec::ZeppStep { account_id, step } = &task.spec else {
        return Err("这不是刷步任务".into());
    };
    let account = cfg.zepp_account_of(account_id)?;
    let mut tokens = crate::token_cache::load(&state.data_dir);

    let fetch = |app_token: &str, user_id: &str| -> anyhow::Result<Vec<device::Device>> {
        device::list_devices(app_token, user_id, false)
    };

    let mut list = None;
    let cached = tokens.get(&account.user).cloned();
    if let Some(c) = &cached {
        // token 失效或查询失败：走下面的完整登录
        if let Ok(v) = fetch(&c.app_token, &c.user_id) {
            list = Some(v);
        }
    }
    if list.is_none() {
        let t = auth::login(&account.user, &account.password)
            .map_err(|e| format!("登录 Zepp 失败: {e}"))?;
        let v = fetch(&t.app_token, &t.user_id).map_err(|e| format!("查询设备失败: {e}"))?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        // 写回缓存是为了下次打开下拉或执行时少登录一次，不是新增凭据
        tokens.insert(
            account.user.clone(),
            crate::token_cache::CachedToken {
                app_token: t.app_token,
                user_id: t.user_id,
                device_id: v.first().map(|d| d.device_id.clone()).unwrap_or_default(),
                device_name: v
                    .first()
                    .map(|d| d.display_name.clone())
                    .unwrap_or_default(),
                saved_at: now,
            },
        );
        let _ = crate::token_cache::save(&state.data_dir, &tokens);
        list = Some(v);
    }
    let list = list.unwrap_or_default();
    let default_id = list.first().map(|d| d.device_id.clone());
    Ok(list
        .into_iter()
        .map(|d| ZeppDeviceView {
            is_default: Some(&d.device_id) == default_id.as_ref(),
            selected: !step.device_id.is_empty() && step.device_id == d.device_id,
            device_id: d.device_id,
            display_name: d.display_name,
        })
        .collect())
}

/// 手动执行前检查最小间隔：会被拦时返回原因，界面据此弹「仍要执行」二次确认。
///
/// 定时触发不走这里（直接跳过）；手动确认后带 `force=true` 调 `run_task`。
#[tauri::command]
pub fn zepp_min_gap_block(state: State<AppState>, task_id: String) -> Option<String> {
    let cfg = state.config.lock().ok()?.clone();
    let task = cfg.tasks.iter().find(|t| t.id == task_id)?;
    let TaskSpec::ZeppStep { step, .. } = &task.spec else {
        return None;
    };
    let last = crate::runner::last_success_time(&state.data_dir, &task_id);
    crate::runner::min_gap_block(step, last, chrono::Local::now(), false)
}
