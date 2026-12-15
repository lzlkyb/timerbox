//! 更新主流程：检查 → 下载 → 校验 → 安装 → 重启。
//!
//! ## 单飞闸（SingleFlight）必须是 RAII
//!
//! 「检查更新」可能被多处同时触发：启动时自动检查、用户点按钮、设置页打开时预检查。
//! 不拦的话会有两条并发下载同时往同一个目标文件写，进度事件交错、最后落盘的可能是
//! 半截文件。
//!
//! 但这里有个**比并发更隐蔽的问题**：如果闸是手动 `store(true)` / `store(false)`，
//! 那么 `do_check` 中途 panic（解析清单时空指针、某个 `unwrap` 炸了）就再也走不到
//! `store(false)` —— 闸永远为 true，之后**所有**检查都立刻返回「已在检查中」，
//! 而用户只看到「检查更新没反应」，重启软件才能恢复。这与「调度线程 panic 后永久死亡」
//! 是同一类故障，也是同一个解法：让 Drop 释放。
//!
//! ## 状态只存在一处
//!
//! 当前更新的版本、已下载字节、总字节都放在 `LAST_STATE`。前端任何时刻重新打开
//! 窗口都能从 `get_update_state` 拿到真相，不必依赖「事件恰好没漏」——事件是通知，
//! 状态查询才是事实。
//!
//! ## 下载不再走插件的 `download`
//!
//! 改为 `cache`（身份校验 + 跨重启）→ `race`（多源竞速 + 断点续传）→ 官方验签。
//! 原因见 `transfer` 与 `race` 的模块注释：插件的下载器不能续传，也不能换源，
//! 而我们的包同时发布在三条速度差 46 倍的官方地址上。

use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

mod state;

pub use state::*;

mod stage;

mod install;

pub use install::*;
use stage::*;

pub mod cache;

mod download;

pub mod policy;

pub mod race;

pub mod race_policy;

pub mod safety;

/// 安装前预检：现在有没有任务在跑。
///
/// 前端在更新弹框打开期间轮询它，好在用户**点之前**就说明「现在更新会打断什么」。
/// 命令定义在这里（而不是 `safety` 里）是为了注册表路径统一：`#[tauri::command]`
/// 生成的宏符号只在定义它的模块可见，`pub use` 带不出来。
#[tauri::command]
pub fn update_activity(app_state: tauri::State<'_, AppState>) -> safety::UpdateActivity {
    safety::activity(&app_state)
}

pub mod sources;

pub mod transfer;

// 诊断工具：`timerbox.exe --verify-update-channel` 走完整链路并打印每一步结果。
// 不属于产品功能，但它能验证「集成测试覆盖不到的那三段接线」。
pub mod verify_channel;

use crate::app_state::AppState;
use cache::PackageDownloadError;

/// 全局单飞闸。`true` = 有检查/下载/安装在进行。
static IN_FLIGHT: AtomicBool = AtomicBool::new(false);

/// 已检查到、等待用户确认的更新。
static SESSION: LazyLock<Mutex<Session>> = LazyLock::new(|| Mutex::new(Session::default()));

/// 取消下载的信号。不是所有平台都能真正中断 reqwest，但用它阻止进度回写。
static CANCELLED: AtomicBool = AtomicBool::new(false);

/// 上一次广播的状态。前端新窗口打开时直接读它，不必等下一次事件。
static LAST_STATE: LazyLock<Mutex<UpdateState>> =
    LazyLock::new(|| Mutex::new(UpdateState::default()));

// 不占用更新单飞闸，下载和验签期间也必须能提高最低版本。串行刷新避免旧请求后到。
static REFRESHED: tokio::sync::Mutex<Option<std::time::Instant>> =
    tokio::sync::Mutex::const_new(None);
static CURRENT: Mutex<Option<policy::Resolution>> = Mutex::new(None);

pub(super) fn eligible(version: &str) -> bool {
    CURRENT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(policy::Resolution::minimum)
        .is_none_or(|min| policy::requirement_reachable(&min, Some(version)))
}

async fn refresh_policy(app: &AppHandle, force: bool) -> Option<policy::Resolution> {
    let requested = std::time::Instant::now();
    let mut refreshed = REFRESHED.lock().await;
    let memory = CURRENT.lock().unwrap_or_else(|e| e.into_inner()).clone();
    // 手动检查可能与前端策略刷新同时到达，一次请求足够。
    if refreshed
        .is_some_and(|at| at >= requested || (!force && at.elapsed() < Duration::from_secs(300)))
    {
        return memory;
    }
    let dir = data_dir(app);
    let current = app.package_info().version.to_string();
    let next = if std::env::var("TIMERBOX_SKIP_FORCE_UPDATE").is_ok_and(|v| !v.trim().is_empty()) {
        None
    } else {
        policy::resolve(app, &dir, &current, memory).await
    };
    // 和进度、验签完成、缓存提交共用会话锁，禁止旧包在失效通知之后重新出现。
    let mut session = lock_session();
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = next.clone();
    *refreshed = Some(std::time::Instant::now());
    if let Some(min) = next.as_ref().and_then(policy::Resolution::minimum)
        && let Some(state) = invalidate(
            &mut session,
            &dir,
            &get_update_state().phase,
            |v| policy::requirement_reachable(&min, Some(v)),
            &CANCELLED,
        )
    {
        publish(app, state);
    }
    next
}

#[tauri::command]
pub async fn update_policy_verdict(app: AppHandle) -> Result<Option<serde_json::Value>, String> {
    let Some(resolution) = refresh_policy(&app, true).await else {
        return Ok(None);
    };
    if resolution.minimum().is_none() {
        return Ok(resolution.response(true));
    }
    let manifest = sources::check_all(&app).await;
    // 等清单期间可能已经收到撤销或提高最低版本的新策略，不能用旧响应覆盖它。
    let current = CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    let Some(current) = current.as_ref() else {
        return Ok(None);
    };
    let reachable = match (current.minimum(), manifest) {
        (Some(min), Ok(updates)) => {
            policy::requirement_reachable(&min, updates.first().map(|u| u.version.as_str()))
        }
        (_, Err((_, kind))) => {
            log::warn!("[UpdatePolicy] 无法核对最低版本（{kind}）");
            true
        }
        (None, _) => true,
    };
    Ok(current.response(reachable))
}

#[tauri::command]
pub async fn check_update(app: AppHandle, manual: Option<bool>) -> Result<bool, String> {
    let Some(_flight) = SingleFlight::acquire(&IN_FLIGHT) else {
        return Ok(false);
    };
    if get_update_state().phase == "ready" {
        return Ok(false);
    }
    publish(
        &app,
        UpdateState {
            phase: "checking".into(),
            ..Default::default()
        },
    );
    // 启动时检查与策略轮询可能并发，任何缓存恢复都必须等到首次判定完成。
    refresh_policy(&app, manual.unwrap_or(false)).await;
    let result = sources::check_all_with_origin(&app).await;
    match reconcile(&app, result, None).await {
        Ok(Candidate::None) => Ok(false),
        Ok(_) => Ok(true),
        Err(error) => Err(error),
    }
}

#[tauri::command]
pub async fn download_update(
    app: AppHandle,
    version: Option<String>,
    automatic: Option<bool>,
) -> Result<(), String> {
    let Some(_flight) = SingleFlight::acquire(&IN_FLIGHT) else {
        return Err("已有更新任务在进行".into());
    };
    if get_update_state().phase == "ready" {
        return Ok(());
    }
    let automatic = automatic.unwrap_or(false);
    CANCELLED.store(false, Ordering::SeqCst);
    let expected = {
        let session = lock_session();
        let expected = session.latest.clone();
        publish(
            &app,
            UpdateState {
                phase: "downloading".into(),
                automatic,
                info: expected.clone(),
                ..Default::default()
            },
        );
        expected
    };
    // 用户可能在托盘判定允许之后、发布下载状态之前关掉预下载。
    if automatic && !crate::tray_update::preload_enabled() {
        return finish_cancel(&app);
    }
    refresh_policy(&app, false).await;
    let result =
        match download::cancellable(sources::check_all_with_origin(&app), version.as_deref()).await
        {
            Ok(result) => result,
            Err(_) => return finish_cancel(&app),
        };
    let request = Request {
        version: version.as_deref(),
        expected: expected.as_ref(),
    };
    let Candidate::Download(updates, custom) = reconcile(&app, result, Some(request)).await? else {
        return Ok(());
    };
    match download::run(&app, updates, custom).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind == "cancelled" => finish_cancel(&app),
        Err(e) => {
            let mut session = lock_session();
            if !session.active() {
                return Err(stale(&app, &mut session));
            }
            log::warn!("下载更新失败（{}）", e.kind);
            publish(
                &app,
                failed_state(&e.message, e.kind, session.latest.clone()),
            );
            Err(e.message)
        }
    }
}

fn finish_cancel(app: &AppHandle) -> Result<(), String> {
    let mut session = lock_session();
    if !session.active() {
        return Err(stale(app, &mut session));
    }
    let state = staged_state(&session).unwrap_or_else(|| UpdateState {
        phase: "available".into(),
        info: session.latest.clone(),
        ..Default::default()
    });
    publish(app, state);
    Ok(())
}

#[cfg(test)]
mod tests;
