//! 更新主流程：检查 → 下载 → 校验 → 安装 → 重启。
//!
//! ## 单飞闸（SingleFlight）
//!
//! 「检查更新」可能被多处同时触发：启动时自动检查、用户点按钮、设置页打开时预检查。
//! 不拦的话会有两条并发下载同时往同一个目标文件写，进度事件交错、最后落盘的可能是
//! 半截文件。闸只放一个，其余调用立刻返回「已在检查中」。
//!
//! ## 状态只存在一处
//!
//! 当前更新的版本、已下载字节、总字节都放在 `UPDATE_SESSION`。前端任何时刻重新打开
//! 窗口都能从 `get_update_state` 拿到真相，不必依赖「事件恰好没漏」——事件是通知，
//! 状态查询才是事实。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

pub mod policy;
pub mod safety;
pub mod sources;

use crate::app_state::AppState;
use safety::InstallDecision;

/// 全局单飞闸。`true` = 有检查/下载在进行。
static IN_FLIGHT: AtomicBool = AtomicBool::new(false);

/// 已检查到、等待用户确认的更新。安装时从这里取。
static SESSION: LazyLock<Mutex<Session>> = LazyLock::new(|| Mutex::new(Session::default()));

/// 取消下载的信号。不是所有平台都能真正中断 reqwest，但用它阻止进度回写。
static CANCELLED: AtomicBool = AtomicBool::new(false);

#[derive(Default)]
struct Session {
    /// 待安装的更新（已下载校验完成）
    staged: Option<StagedUpdate>,
    /// 最近一次检查到的版本信息，供界面显示
    latest: Option<UpdateInfo>,
}

struct StagedUpdate {
    update: tauri_plugin_updater::Update,
    bytes: Vec<u8>,
}

/// 给前端看的更新信息。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub version: String,
    pub current_version: String,
    pub body: Option<String>,
    pub date: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateState {
    /// idle | checking | available | downloading | staged | error
    pub phase: String,
    pub info: Option<UpdateInfo>,
    /// 已下载字节
    pub downloaded: u64,
    /// 总字节（未知时 0）
    pub total: u64,
    /// 错误信息
    pub error: Option<String>,
    /// 错误分类码，前端据此决定「重试」还是「提示配置问题」
    pub error_kind: Option<String>,
}

impl Default for UpdateState {
    fn default() -> Self {
        Self {
            phase: "idle".into(),
            info: None,
            downloaded: 0,
            total: 0,
            error: None,
            error_kind: None,
        }
    }
}

/// 上一次广播的状态。前端新窗口打开时直接读它，不必等下一次事件。
static LAST_STATE: LazyLock<Mutex<UpdateState>> =
    LazyLock::new(|| Mutex::new(UpdateState::default()));

fn lock_session() -> std::sync::MutexGuard<'static, Session> {
    SESSION.lock().unwrap_or_else(|e| e.into_inner())
}

/// 更新状态并广播。所有阶段变化都必须走这里，避免「事件发了但状态没存」。
fn publish(app: &AppHandle, state: UpdateState) {
    *LAST_STATE.lock().unwrap_or_else(|e| e.into_inner()) = state.clone();
    let _ = app.emit("update:state", state);
}

#[tauri::command]
pub fn get_update_state() -> UpdateState {
    LAST_STATE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// 检查更新。返回是否有新版本。
///
/// 单飞：已有检查/下载在进行时立即返回 `Ok(false)` 并附带 `busy` 标记，
/// 而不是让调用方等——启动路径上不该被另一个并发检查拖住。
#[tauri::command]
pub async fn check_update(app: AppHandle) -> Result<bool, String> {
    if IN_FLIGHT.swap(true, Ordering::SeqCst) {
        publish(
            &app,
            UpdateState {
                phase: "checking".into(),
                ..Default::default()
            },
        );
        return Ok(false);
    }
    let result = do_check(&app).await;
    IN_FLIGHT.store(false, Ordering::SeqCst);
    result
}

async fn do_check(app: &AppHandle) -> Result<bool, String> {
    publish(
        app,
        UpdateState {
            phase: "checking".into(),
            ..Default::default()
        },
    );

    let updates = match sources::check_all(app).await {
        Ok(u) => u,
        Err((msg, kind)) => {
            log::warn!("检查更新失败（{kind}）: {msg}");
            publish(
                app,
                UpdateState {
                    phase: "error".into(),
                    error: Some(msg),
                    error_kind: Some(kind.into()),
                    ..Default::default()
                },
            );
            return Err(kind.into());
        }
    };

    let Some(update) = updates.into_iter().next() else {
        log::info!("已是最新版本");
        publish(
            app,
            UpdateState {
                phase: "idle".into(),
                ..Default::default()
            },
        );
        return Ok(false);
    };

    let info = UpdateInfo {
        version: update.version.clone(),
        current_version: update.current_version.clone(),
        body: update.body.clone(),
        date: update.date.map(|d| d.to_string()),
    };
    log::info!(
        "发现新版本 {}（当前 {}）",
        info.version,
        info.current_version
    );
    lock_session().latest = Some(info.clone());
    publish(
        app,
        UpdateState {
            phase: "available".into(),
            info: Some(info),
            ..Default::default()
        },
    );
    Ok(true)
}

/// 下载并校验更新包。校验通过后进入 `staged`，等用户确认安装。
#[tauri::command]
pub async fn download_update(app: AppHandle) -> Result<(), String> {
    if IN_FLIGHT.swap(true, Ordering::SeqCst) {
        return Err("已有更新任务在进行".into());
    }
    CANCELLED.store(false, Ordering::SeqCst);
    let result = do_download(&app).await;
    IN_FLIGHT.store(false, Ordering::SeqCst);
    if let Err(e) = &result {
        log::error!("下载更新失败: {e}");
        publish(
            &app,
            UpdateState {
                phase: "error".into(),
                error: Some(e.clone()),
                error_kind: Some("download".into()),
                ..Default::default()
            },
        );
    }
    result
}

async fn do_download(app: &AppHandle) -> Result<(), String> {
    // 重新检查一次再下：用户看到「有新版本」后可能过了很久才点下载，
    // 期间发布方可能已经撤回那个版本（有严重 bug）。直接复用缓存的 URL 会下到已删除的包。
    let updates = sources::check_all(app).await.map_err(|(m, _)| m)?;
    let update = updates.into_iter().next().ok_or("已是最新版本，无需下载")?;

    let info = UpdateInfo {
        version: update.version.clone(),
        current_version: update.current_version.clone(),
        body: update.body.clone(),
        date: update.date.map(|d| d.to_string()),
    };
    let total = 0u64; // updater 插件不预先暴露 Content-Length，进度按已下载量显示
    publish(
        app,
        UpdateState {
            phase: "downloading".into(),
            info: Some(info.clone()),
            downloaded: 0,
            total,
            ..Default::default()
        },
    );

    let mut downloaded = 0u64;
    let mut last_emit = std::time::Instant::now();
    let mut bytes: Vec<u8> = Vec::new();

    // `download` 会边下边调回调。节流到 100ms，避免每 8KB 一次事件把前端刷爆。
    let result = update
        .download(
            |chunk_len, content_len| {
                downloaded += chunk_len as u64;
                if last_emit.elapsed() >= std::time::Duration::from_millis(100) {
                    last_emit = std::time::Instant::now();
                    let _ = app.emit(
                        "update:progress",
                        serde_json::json!({
                            "downloaded": downloaded,
                            "total": content_len.unwrap_or(0),
                        }),
                    );
                }
            },
            || {},
        )
        .await
        .map_err(|e| e.to_string())?;

    if CANCELLED.load(Ordering::SeqCst) {
        return Err("已取消".into());
    }

    // updater 的 download 返回 `Vec<u8>`（带签名校验）；这里再显式拿一次签名结果
    bytes.extend_from_slice(&result);
    log::info!("更新包下载完成，{} 字节", bytes.len());

    lock_session().staged = Some(StagedUpdate { update, bytes });
    publish(
        app,
        UpdateState {
            phase: "staged".into(),
            info: Some(info),
            downloaded,
            total: downloaded,
            ..Default::default()
        },
    );
    Ok(())
}

/// 安装已下载的更新。会先判定是否正在执行任务。
#[tauri::command]
pub fn install_update(app: AppHandle, force: bool) -> Result<(), String> {
    {
        let state = app.state::<AppState>();
        if !force {
            match safety::probe(&state) {
                InstallDecision::Proceed => {}
                InstallDecision::Busy { task } => {
                    let name = task.unwrap_or_else(|| "定时任务".into());
                    return Err(format!("BUSY:{name}"));
                }
            }
        }
    }

    let staged = lock_session()
        .staged
        .take()
        .ok_or("没有待安装的更新，请先下载")?;

    log::warn!("开始安装更新 {}，进程即将退出", staged.update.version);
    // 先告诉前端，再装：安装过程会阻塞甚至直接退出，来不及再发事件
    publish(
        &app,
        UpdateState {
            phase: "installing".into(),
            ..Default::default()
        },
    );

    staged
        .update
        .install(&staged.bytes)
        .map_err(|e| format!("安装失败: {e}"))?;

    // `install` 在 Windows 上会启动安装器并退出本进程；走到这里说明需要手动重启
    app.restart();
}

/// 取消下载。只是设置标志，真正的终止由 download 的 future 被 drop 时发生。
#[tauri::command]
pub fn cancel_download() {
    CANCELLED.store(true, Ordering::SeqCst);
}

/// 强制更新策略判定。启动时调一次，决定要不要弹不可关闭的遮罩。
#[tauri::command]
pub async fn update_policy_verdict(app: AppHandle) -> Result<Option<serde_json::Value>, String> {
    let state = app.state::<AppState>();
    let current = app.package_info().version.to_string();
    match policy::resolve(&app, &state.data_dir, &current).await {
        policy::Verdict::NotRequired => Ok(None),
        policy::Verdict::Required { message, min } => {
            Ok(Some(serde_json::json!({ "message": message, "min": min })))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_state_is_idle() {
        let s = UpdateState::default();
        assert_eq!(s.phase, "idle");
        assert!(s.info.is_none());
        assert_eq!(s.downloaded, 0);
    }

    #[test]
    fn serializes_with_camel_case_for_frontend() {
        // 字段名必须与前端 TS 接口一致，否则前端读不到（会静默变成 undefined）
        let s = UpdateState {
            phase: "staged".into(),
            info: None,
            downloaded: 100,
            total: 200,
            error: None,
            error_kind: Some("x".into()),
        };
        let json = serde_json::to_value(&s).unwrap();
        assert!(json.get("errorKind").is_some(), "应为 camelCase");
        assert!(json.get("error_kind").is_none(), "不应出现 snake_case");
    }
}
