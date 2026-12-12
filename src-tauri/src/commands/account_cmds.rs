//! 账号管理命令。
//!
//! 从 `commands.rs` 单文件拆出，纯搬移，逻辑未改。

use std::time::Duration;

use tauri::{AppHandle, Manager, State};

use super::exec::try_acquire;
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
    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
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
    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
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

/// 删除账号，连同它的登录凭据。
///
/// 要等正在跑的那一轮任务结束（见 [`remove_account_core`]），所以放到阻塞线程里，
/// 不占着命令线程。
#[tauri::command]
pub async fn remove_account(app: AppHandle, user: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        remove_account_core(&state, &user, Duration::from_secs(30))
    })
    .await
    .map_err(|e| e.to_string())?
}

fn remove_account_core(state: &AppState, user: &str, wait: Duration) -> Result<(), String> {
    let target = auth::normalize_user(user.trim());
    // 与执行互斥。一轮刷步开始时读走整份 token 缓存、结束时整份写回：不互斥的话，
    // 正在跑的那一轮会把刚删掉的账号的凭据原样写回磁盘 —— 账号已经不在了，
    // 以后再没有入口能清掉它。
    let _run = try_acquire(&state.run_lock, wait).ok_or("任务正在执行，等它跑完再删除账号")?;

    // 先清凭据、后删账号。凭据清不掉就到此为止：账号还在，用户还能再试一次；
    // 反过来做的话，账号没了而凭据留在盘上，就没人能收拾了。
    let mut tokens = token_cache::load(&state.data_dir);
    let mut hit = tokens.remove(&target).is_some();
    hit |= tokens.remove(user).is_some();
    if hit {
        token_cache::save(&state.data_dir, &tokens)
            .map_err(|e| format!("账号没有删除：它的登录凭据没能从磁盘清除（{e}）"))?;
    }

    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    cfg.accounts.retain(|a| a.user != target && a.user != user);
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_account_enabled(
    state: State<AppState>,
    user: String,
    enabled: bool,
) -> Result<(), String> {
    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(a) = cfg.accounts.iter_mut().find(|a| a.user == user) {
        a.enabled = enabled;
    }
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use crate::token_cache::{CachedToken, TokenMap};
    use std::path::Path;

    fn tmp_dir(tag: &str) -> std::path::PathBuf {
        let d =
            std::env::temp_dir().join(format!("timerbox_account_{tag}_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// 一个账号，磁盘上有它的配置和登录凭据。
    fn state_with_account(dir: &Path) -> (AppState, String) {
        let user = auth::normalize_user("13800138000");
        let cfg = AppConfig {
            accounts: vec![Account {
                user: user.clone(),
                password: "pw".into(),
                enabled: true,
            }],
            ..AppConfig::default()
        };
        config::save(dir, &cfg).unwrap();
        let mut tokens = TokenMap::new();
        tokens.insert(
            user.clone(),
            CachedToken {
                app_token: "app-token".into(),
                user_id: "u".into(),
                device_id: "d".into(),
                device_name: "手环".into(),
                saved_at: 0,
            },
        );
        token_cache::save(dir, &tokens).unwrap();
        (AppState::new(dir.to_path_buf(), cfg), user)
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn removing_an_account_takes_its_saved_token_with_it() {
        let dir = tmp_dir("remove");
        let (state, user) = state_with_account(&dir);

        remove_account_core(&state, &user, Duration::ZERO).unwrap();

        assert!(state.config.lock().unwrap().accounts.is_empty());
        assert!(
            !token_cache::load(&dir).contains_key(&user),
            "账号删了，磁盘上的 app_token 不能留下"
        );
        cleanup(&dir);
    }

    #[test]
    fn a_running_task_blocks_the_removal_instead_of_letting_it_resurface() {
        let dir = tmp_dir("busy");
        let (state, user) = state_with_account(&dir);
        // 那一轮刷步正拿着执行锁：它结束时会把整份凭据缓存写回磁盘
        let _run = state.run_lock.lock().unwrap();

        let err = remove_account_core(&state, &user, Duration::ZERO).unwrap_err();

        assert!(err.contains("任务正在执行"), "{err}");
        // 账号和凭据都原样留着：等那一轮跑完，用户还能再删一次
        assert_eq!(state.config.lock().unwrap().accounts.len(), 1);
        assert!(token_cache::load(&dir).contains_key(&user));
        drop(_run);
        cleanup(&dir);
    }
}
