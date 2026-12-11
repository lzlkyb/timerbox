//! 账号管理命令。
//!
//! 从 `commands.rs` 单文件拆出，纯搬移，逻辑未改。

use tauri::State;

use crate::app_state::AppState;
use crate::config::{self, Account};
use crate::token_cache;
use crate::zepp::auth;

/// 单独设置某账号密码。密码不走 get_config，只能单向写入。
#[tauri::command]
pub fn set_password(state: State<AppState>, user: String, password: String) -> Result<(), String> {
    if password.is_empty() {
        return Err("密码不能为空".into());
    }
    let target = auth::normalize_user(user.trim());
    let mut cfg = state.config.lock().map_err(|e| e.to_string())?;
    let acc = cfg
        .accounts
        .iter_mut()
        .find(|a| a.user == target || a.user == user)
        .ok_or_else(|| "账号不存在".to_string())?;
    acc.password = password;
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn add_account(state: State<AppState>, user: String, password: String) -> Result<(), String> {
    let trimmed = user.trim();
    if trimmed.is_empty() {
        return Err("账号不能为空".into());
    }
    if password.is_empty() {
        return Err("密码不能为空".into());
    }
    // 统一成规范写法，避免 13800138000 与 +8613800138000 被当成两个账号
    let user = auth::normalize_user(trimmed);
    let mut cfg = state.config.lock().map_err(|e| e.to_string())?;
    if cfg.accounts.iter().any(|a| a.user == user) {
        return Err("账号已存在".into());
    }
    cfg.accounts.push(Account {
        user,
        password,
        enabled: true,
    });
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn remove_account(state: State<AppState>, user: String) -> Result<(), String> {
    let target = auth::normalize_user(user.trim());
    {
        let mut cfg = state.config.lock().map_err(|e| e.to_string())?;
        cfg.accounts.retain(|a| a.user != target && a.user != user);
        config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    }
    // 账号删掉后，token 缓存里的 app_token 也要清干净，否则凭据仍留在磁盘上
    let mut tokens = token_cache::load(&state.data_dir);
    let mut hit = tokens.remove(&target).is_some();
    hit |= tokens.remove(&user).is_some();
    if hit {
        let _ = token_cache::save(&state.data_dir, &tokens);
    }
    Ok(())
}

#[tauri::command]
pub fn set_account_enabled(
    state: State<AppState>,
    user: String,
    enabled: bool,
) -> Result<(), String> {
    let mut cfg = state.config.lock().map_err(|e| e.to_string())?;
    if let Some(a) = cfg.accounts.iter_mut().find(|a| a.user == user) {
        a.enabled = enabled;
    }
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())
}
