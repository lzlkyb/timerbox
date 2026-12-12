//! 账号管理命令。
//!
//! 从 `commands.rs` 单文件拆出，纯搬移，逻辑未改。

use std::time::Duration;

use tauri::{AppHandle, Manager, State};

use super::exec::try_acquire;
use crate::app_state::AppState;
use crate::cloud::creds;
use crate::config::{self, Account, TaskSpec};
use crate::token_cache;
use crate::zepp::auth;

/// 单独设置某账号密码。密码不走 get_config，只能单向写入。
#[tauri::command]
pub fn set_password(
    app: AppHandle,
    state: State<AppState>,
    user: String,
    password: String,
) -> Result<(), String> {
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
    // 有刷步任务由云端执行、而云端拿着的正是这个账号的密码时：密码换了，云端那份要
    // 跟着换。云端刷步的前提是恰好一个启用的账号，所以「就是这个账号」等价于它是
    // 唯一启用的那个。
    let enabled: Vec<&Account> = cfg.accounts.iter().filter(|a| a.enabled).collect();
    let cloud_uses_it = matches!(enabled.as_slice(), [one] if one.user == target);
    let cloud_zepp = cfg
        .tasks
        .iter()
        .find(|t| t.cloud && matches!(t.spec, TaskSpec::ZeppStep { .. }))
        .map(|t| t.id.clone());
    drop(cfg);
    if cloud_uses_it && let Some(task) = cloud_zepp {
        creds::refresh_zepp(app, task);
    }
    Ok(())
}

#[tauri::command]
pub fn add_account(state: State<AppState>, user: String, password: String) -> Result<(), String> {
    add_account_core(&state, &user, &password)
}

/// `add_account` 的内核，抽出来是为了能在测试里直接跑（不依赖 Tauri 的 `State`）。
pub fn add_account_core(state: &AppState, user: &str, password: &str) -> Result<(), String> {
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
        password: password.to_string(),
        enabled: true,
    });
    // 有刷步任务由云端执行时，云端只认得一个启用的账号。先过检查再落盘
    if let Err(e) = config::check_cloud(&cfg) {
        cfg.accounts.pop();
        return Err(e);
    }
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

    // 有刷步任务由云端执行时，云端只认得一个启用的账号：把最后一个启用的账号删掉，
    // 那个任务就两边都跑不了了。先在一份副本上过检查，不通过就什么都不动。
    let blocked = {
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        let mut after = cfg.clone();
        after
            .accounts
            .retain(|a| a.user != target && a.user != user);
        config::check_cloud(&after).err()
    };
    if let Some(reason) = blocked {
        return Err(reason);
    }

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
    set_account_enabled_core(&state, &user, enabled)
}

/// `set_account_enabled` 的内核，理由同 [`add_account_core`]。
pub fn set_account_enabled_core(state: &AppState, user: &str, enabled: bool) -> Result<(), String> {
    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let Some(index) = cfg.accounts.iter().position(|a| a.user == user) else {
        return config::save(&state.data_dir, &cfg).map_err(|e| e.to_string());
    };
    // 拨回去要还原成**原来的**状态，不能取反：把已经停用的账号再停用一次
    // （幂等调用、界面连点）时取反会把它意外启用，而这次调用本来什么都没要改。
    let was = cfg.accounts[index].enabled;
    cfg.accounts[index].enabled = enabled;
    // 有刷步任务由云端执行时，启用账号的个数是它的前提：不满足就把开关拨回去
    if let Err(e) = config::check_cloud(&cfg) {
        cfg.accounts[index].enabled = was;
        return Err(e);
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

    /// 刷步任务由云端执行的前提是恰好一个启用的账号。开着的时候，加账号、停用、删除
    /// 都会被挡下来并说明怎么办 —— 否则那个任务会变成云端不跑、本地也不跑。
    #[test]
    fn account_changes_cannot_break_a_task_running_in_the_cloud() {
        let dir = tmp_dir("cloud");
        let user = auth::normalize_user("13800138000");
        let mut cfg = AppConfig {
            accounts: vec![Account {
                user: user.clone(),
                password: "pw".into(),
                enabled: true,
            }],
            ..AppConfig::default()
        };
        cfg.tasks[0].cloud = true;
        config::save(&dir, &cfg).unwrap();
        let state = AppState::new(dir.clone(), cfg);

        let err = add_account_core(&state, "a@b.c", "pw").unwrap_err();
        assert!(err.contains("云端刷步目前只支持单个启用的账号"), "{err}");
        assert!(err.contains("请先关闭"), "{err}");
        assert_eq!(
            state.config.lock().unwrap().accounts.len(),
            1,
            "被拒绝的添加不能留下账号"
        );

        let err = set_account_enabled_core(&state, &user, false).unwrap_err();
        assert!(err.contains("请先关闭"), "{err}");
        assert!(
            state.config.lock().unwrap().accounts[0].enabled,
            "开关要拨回去"
        );
        assert!(config::load(&dir).accounts[0].enabled, "磁盘上也没动");

        assert!(remove_account_core(&state, &user, Duration::ZERO).is_err());
        assert_eq!(state.config.lock().unwrap().accounts.len(), 1);

        // 关掉云端执行之后，这些操作照常
        state.config.lock().unwrap().tasks[0].cloud = false;
        add_account_core(&state, "a@b.c", "pw").unwrap();
        set_account_enabled_core(&state, &user, false).unwrap();
        remove_account_core(&state, &user, Duration::ZERO).unwrap();
        assert_eq!(state.config.lock().unwrap().accounts.len(), 1);
        cleanup(&dir);
    }

    /// 把已经停用的账号再停用一次是幂等的：云端执行的前提不满足时照样报错，
    /// 但账号必须还是停用 —— 早期实现回滚成「取反」，会把它意外启用。
    #[test]
    fn stopping_an_already_stopped_account_does_not_switch_it_on() {
        let dir = tmp_dir("idempotent");
        let user = auth::normalize_user("13800138000");
        let mut cfg = AppConfig {
            accounts: vec![Account {
                user: user.clone(),
                password: "pw".into(),
                enabled: false,
            }],
            ..AppConfig::default()
        };
        cfg.tasks[0].cloud = true;
        // 这份配置本身已经不满足云端执行的前提（0 个启用账号），直接摆进内存
        let state = AppState::new(dir.clone(), cfg);

        let err = set_account_enabled_core(&state, &user, false).unwrap_err();
        assert!(err.contains("云端刷步"), "{err}");
        assert!(
            !state.config.lock().unwrap().accounts[0].enabled,
            "幂等的停用不该把开关拨成启用"
        );
        cleanup(&dir);
    }
}
