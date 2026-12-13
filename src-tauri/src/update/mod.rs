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

/// 检查更新。返回是否有新版本。
///
/// 单飞：已有检查/下载在进行时立即返回 `Ok(false)`，而不是让调用方等——
/// 启动路径上不该被另一个并发检查拖住。
#[tauri::command]
pub async fn check_update(app: AppHandle) -> Result<bool, String> {
    let Some(_flight) = SingleFlight::acquire(&IN_FLIGHT) else {
        return Ok(false);
    };

    if let Some(state) = staged_state() {
        publish(&app, state);
        return Ok(true);
    }

    // 先清掉没有清单的孤包/残片，再看磁盘上有没有下好的包。
    // 顺序不能反：restore 失败后直接清包会连「已下载待安装」一起删。
    cache::cleanup_orphans(&data_dir(&app));

    // 重启后先看磁盘上有没有下好的包 —— 但只把它当候选：要不要用，由远端说了算。
    let cached = load_cached(&app).await;

    publish(
        &app,
        UpdateState {
            phase: "checking".into(),
            ..Default::default()
        },
    );

    let updates = match sources::check_all(&app).await {
        Ok(u) => u,
        Err((msg, kind)) => {
            // 查不到远端（多半是断网）：磁盘上有验过签的包就照样可以装，
            // 不必等网络恢复。错误留给日志，界面上是「已下载待安装」。
            if let Some(staged) = cached {
                log::info!(
                    "检查更新失败（{kind}），改用磁盘上已下载的更新包 {}",
                    staged.update.version
                );
                stage(&app, staged, true);
                return Ok(true);
            }
            log::warn!("检查更新失败（{kind}）: {msg}");
            publish(
                &app,
                UpdateState {
                    phase: "error".into(),
                    error: Some(check_failure(kind)),
                    error_kind: Some(kind.into()),
                    ..Default::default()
                },
            );
            return Err(check_failure(kind));
        }
    };

    let Some(update) = updates.into_iter().next() else {
        // 远端已经不提供任何新版本：磁盘上那份（被撤回，或装过又回滚）不再该装
        if let Some(staged) = cached {
            log::info!("缓存的更新包 {} 已不再提供，清理", staged.update.version);
            cache::clear(&cache::package_path(&data_dir(&app)));
        }
        log::info!("已是最新版本");
        publish(
            &app,
            UpdateState {
                phase: "idle".into(),
                ..Default::default()
            },
        );
        return Ok(false);
    };

    // 远端仍在提供同一个包：直接进入「待安装」，不用重新下载。
    // 版本与签名都要对上 —— 版本被撤回、或同一版本重新发布过，都以远端为准。
    if let Some(staged) = cached {
        if staged.update.version == update.version && staged.update.signature == update.signature {
            log::info!("远端仍在提供 {}，直接使用已下载的包", update.version);
            stage(&app, staged, true);
            return Ok(true);
        }
        log::info!(
            "磁盘上缓存的更新包 {} 已过时（远端最新 {}），清理",
            staged.update.version,
            update.version
        );
        cache::clear(&cache::package_path(&data_dir(&app)));
    }

    let info = info_of(&update);
    log::info!(
        "发现新版本 {}（当前 {}）",
        info.version,
        info.current_version
    );
    lock_session().latest = Some(info.clone());
    publish(
        &app,
        UpdateState {
            phase: "available".into(),
            info: Some(info),
            ..Default::default()
        },
    );
    Ok(true)
}

/// 读回磁盘上「已下载待安装」的包，作为候选。
///
/// 三个前置条件缺一不可：清单能重建 `Update`、包体 id 匹配、**验签通过**。
/// 验签放在这里（而不是只在安装时）是因为：恢复出来的包会直接显示给用户
/// 「已下载，点安装」，如果包其实是坏的，用户点了才发现，中间这几步全是误导。
///
/// 只读不发布：用不用它由 [`check_update`] 按远端的回答决定 —— 下载入口会重新
/// 查一次清单以防版本被撤回，恢复路径没有理由更松。
async fn load_cached(app: &AppHandle) -> Option<StagedUpdate> {
    let dir = data_dir(app);
    let path = cache::package_path(&dir);
    let raw = cache::read_metadata(&path)?;
    let updater = app.updater_builder().build().ok()?;
    let update = updater.restore_update(raw).ok()??;
    // 缓存的是当前已装版本或更旧的版本：清掉，别让用户「升级」到旧版
    if sources::version_cmp(&update.version, &update.current_version) != std::cmp::Ordering::Greater
    {
        log::info!("缓存包 {} 不比当前版本新，清理", update.version);
        cache::clear(&path);
        return None;
    }

    let candidate = update.clone();
    let load_path = path.clone();
    // 验签要读完整包并算 minisign，放到阻塞线程别卡 IPC
    let bytes = tokio::task::spawn_blocking(move || {
        cache::cached_package(&load_path, &candidate.version, &candidate.signature, |b| {
            candidate.verify(b).is_ok()
        })
    })
    .await
    .ok()
    .flatten();
    let Some(bytes) = bytes else {
        // id 或签名对不上：清掉，避免下次启动又做一遍无用功
        cache::clear(&path);
        return None;
    };
    Some(StagedUpdate { update, bytes })
}

#[tauri::command]
pub async fn download_update(app: AppHandle) -> Result<(), String> {
    let Some(_flight) = SingleFlight::acquire(&IN_FLIGHT) else {
        return Err("已有更新任务在进行".into());
    };
    // 安装失败后仍有可用包时必须同时恢复 UI，不能只返回成功却留在 error。
    if let Some(state) = staged_state() {
        publish(&app, state);
        return Ok(());
    }
    CANCELLED.store(false, Ordering::SeqCst);
    publish(
        &app,
        UpdateState {
            phase: "downloading".into(),
            info: lock_session().latest.clone(),
            ..Default::default()
        },
    );

    match download::run(&app).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind == "cancelled" => {
            log::info!("用户取消更新下载");
            publish(
                &app,
                UpdateState {
                    phase: "available".into(),
                    info: lock_session().latest.clone(),
                    ..Default::default()
                },
            );
            Ok(())
        }
        Err(e) => {
            log::error!("下载更新失败（{}）: {}", e.kind, e.message);
            // 带上版本信息：错误面板上仍要能看出是哪个版本没下下来
            publish(
                &app,
                failed_state(&e.message, e.kind, lock_session().latest.clone()),
            );
            Err(e.message)
        }
    }
}

/// 强制更新策略判定。启动时调一次，决定要不要弹不可关闭的遮罩。
///
/// 前端「重新检查策略」也走这里：不缓存判定结果，每次都重新拉远端并回退本地缓存。
#[tauri::command]
pub async fn update_policy_verdict(app: AppHandle) -> Result<Option<serde_json::Value>, String> {
    // 排查用逃生开关：只影响本次判定，不写任何状态。
    if std::env::var("TIMERBOX_SKIP_FORCE_UPDATE")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false)
    {
        log::warn!("TIMERBOX_SKIP_FORCE_UPDATE 已设置，本次跳过强制更新判定");
        return Ok(None);
    }

    let state = app.state::<AppState>();
    let current = app.package_info().version.to_string();
    let resolution = policy::resolve(&app, &state.data_dir, &current).await;
    log::info!(
        "[UpdatePolicy] source={} current={} latest={} verdict={:?}",
        resolution.source,
        resolution.current,
        resolution.latest.as_deref().unwrap_or("-"),
        resolution.verdict
    );
    match resolution.verdict {
        policy::Verdict::NotRequired => Ok(None),
        policy::Verdict::Required { message, min } => {
            // 最低版本必须真的发得出来，否则遮罩只会把用户锁在一个装不到的版本上。
            // 查得到清单就按清单核对（哪怕答案是「已是最新」）；查不到（断网）时
            // 无从核对，维持强制 —— 不能因为网络抖动就把策略放掉。
            match sources::check_all(&app).await {
                Ok(updates) => {
                    let newest = updates.first().map(|u| u.version.as_str());
                    if !policy::requirement_reachable(&min, newest) {
                        let got = newest.unwrap_or("（没有可用的新版本）");
                        log::error!(
                            "[UpdatePolicy] 策略要求 ≥ {min}，但清单里最新只有 {got}，暂不强制"
                        );
                        return Ok(None);
                    }
                }
                Err((msg, kind)) => {
                    log::warn!("[UpdatePolicy] 无法核对最低版本是否已发布（{kind}）: {msg}");
                }
            }
            Ok(Some(serde_json::json!({
                "message": message,
                "min": min,
                "currentVersion": resolution.current,
                "source": resolution.source,
            })))
        }
    }
}

#[cfg(test)]
mod tests;
