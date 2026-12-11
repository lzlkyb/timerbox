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

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

pub mod cache;
pub mod policy;
pub mod race;
pub mod race_policy;
pub mod safety;
pub mod sources;
pub mod transfer;
// 诊断工具：`timerbox.exe --verify-update-channel` 走完整链路并打印每一步结果。
// 不属于产品功能，但它能验证「集成测试覆盖不到的那三段接线」。
pub mod verify_channel;

use crate::app_state::AppState;
use cache::PackageDownloadError;
use safety::InstallDecision;

/// 全局单飞闸。`true` = 有检查/下载/安装在进行。
static IN_FLIGHT: AtomicBool = AtomicBool::new(false);

/// 已检查到、等待用户确认的更新。
static SESSION: LazyLock<Mutex<Session>> = LazyLock::new(|| Mutex::new(Session::default()));

/// 取消下载的信号。不是所有平台都能真正中断 reqwest，但用它阻止进度回写。
static CANCELLED: AtomicBool = AtomicBool::new(false);

/// RAII 单飞闸。
///
/// 拿不到就返回 `None`，调用方立刻返回「忙」——不在启动路径上排队等另一个检查。
/// `Drop` 保证任何退出路径（含 panic 展开）都会释放。
pub struct SingleFlight(&'static AtomicBool);

impl SingleFlight {
    fn acquire(flag: &'static AtomicBool) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| Self(flag))
    }
}

impl Drop for SingleFlight {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[derive(Default)]
struct Session {
    /// 待安装的更新（已下载校验完成，或从磁盘缓存恢复）
    staged: Option<StagedUpdate>,
    /// 最近一次检查到的版本信息，供界面显示
    latest: Option<UpdateInfo>,
}

struct StagedUpdate {
    update: Update,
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
    /// idle | checking | available | downloading | staged | installing | error
    pub phase: String,
    pub info: Option<UpdateInfo>,
    /// 已下载字节
    pub downloaded: u64,
    /// 总字节（未知时 0）
    pub total: u64,
    /// 是否命中磁盘缓存（重启后恢复的「已下载待安装」）
    pub cached: bool,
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
            cached: false,
            error: None,
            error_kind: None,
        }
    }
}

/// 上一次广播的状态。前端新窗口打开时直接读它，不必等下一次事件。
static LAST_STATE: LazyLock<Mutex<UpdateState>> =
    LazyLock::new(|| Mutex::new(UpdateState::default()));

fn lock_session() -> std::sync::MutexGuard<'static, Session> {
    // 锁毒化不该让更新永久失效：panic 后里面的数据可能不完整，但「没有待安装包」
    // 是安全的解读，用户可以重新检查一次。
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

fn info_of(update: &Update) -> UpdateInfo {
    UpdateInfo {
        version: update.version.clone(),
        current_version: update.current_version.clone(),
        body: update.body.clone(),
        date: update.date.map(|d| d.to_string()),
    }
}

fn data_dir(app: &AppHandle) -> PathBuf {
    app.state::<AppState>().data_dir.clone()
}

/// 检查更新。返回是否有新版本。
///
/// 单飞：已有检查/下载在进行时立即返回 `Ok(false)`，而不是让调用方等——
/// 启动路径上不该被另一个并发检查拖住。
#[tauri::command]
pub async fn check_update(app: AppHandle) -> Result<bool, String> {
    let Some(_flight) = SingleFlight::acquire(&IN_FLIGHT) else {
        return Ok(false);
    };

    // 重启后先看磁盘上有没有下好的包：有的话不必重新检查、重新下载
    if restore_cached(&app).await {
        return Ok(true);
    }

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
            log::warn!("检查更新失败（{kind}）: {msg}");
            publish(
                &app,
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
            &app,
            UpdateState {
                phase: "idle".into(),
                ..Default::default()
            },
        );
        return Ok(false);
    };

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

/// 重启后从磁盘恢复「已下载待安装」状态。
///
/// 返回 `true` 表示恢复成功且界面已切到 `staged`。
///
/// 三个前置条件缺一不可：清单能重建 `Update`、包体 id 匹配、**验签通过**。
/// 验签放在这里（而不是只在安装时）是因为：恢复出来的状态会直接显示给用户
/// 「已下载，点安装」，如果包其实是坏的，用户点了才发现，中间这几步全是误导。
async fn restore_cached(app: &AppHandle) -> bool {
    let dir = data_dir(app);
    let path = cache::package_path(&dir);
    let Some(raw) = cache::read_metadata(&path) else {
        return false;
    };
    let Ok(updater) = app.updater_builder().build() else {
        return false;
    };
    let Ok(Some(update)) = updater.restore_update(raw) else {
        return false;
    };
    // 缓存的是当前已装版本或更旧的版本：清掉，别让用户「升级」到旧版
    if sources::version_cmp(&update.version, &update.current_version) != std::cmp::Ordering::Greater
    {
        log::info!("缓存包 {} 不比当前版本新，清理", update.version);
        cache::clear(&path);
        return false;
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
        return false;
    };

    let info = info_of(&update);
    log::info!(
        "从缓存恢复待安装更新 {}（{} 字节）",
        info.version,
        bytes.len()
    );
    let total = bytes.len() as u64;
    lock_session().staged = Some(StagedUpdate { update, bytes });
    publish(
        app,
        UpdateState {
            phase: "staged".into(),
            info: Some(info),
            downloaded: total,
            total,
            cached: true,
            ..Default::default()
        },
    );
    true
}

/// 下载并校验更新包。校验通过后进入 `staged`，等用户确认安装。
#[tauri::command]
pub async fn download_update(app: AppHandle) -> Result<(), String> {
    // 已经有下好的包（含重启后恢复的）就别再下一次
    if lock_session().staged.is_some() {
        return Ok(());
    }
    let Some(_flight) = SingleFlight::acquire(&IN_FLIGHT) else {
        return Err("已有更新任务在进行".into());
    };
    CANCELLED.store(false, Ordering::SeqCst);

    let result = do_download(&app).await;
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
    let dir = data_dir(app);

    // 重新检查一次再下：用户看到「有新版本」后可能过了很久才点下载，
    // 期间发布方可能已经撤回那个版本（有严重 bug）。直接复用缓存的 URL 会下到已删除的包。
    let (updates, custom) = sources::check_all_with_origin(app)
        .await
        .map_err(|(m, _)| m)?;
    let Some(newest) = updates.first().map(|u| u.version.clone()) else {
        return Err("已是最新版本，无需下载".into());
    };
    // 只下最新那个版本：不同版本混在一起竞速毫无意义（总长度都不一样）
    let same_version: Vec<Update> = updates
        .into_iter()
        .filter(|u| u.version == newest)
        .collect();
    let info = info_of(&same_version[0]);

    publish(
        app,
        UpdateState {
            phase: "downloading".into(),
            info: Some(info.clone()),
            ..Default::default()
        },
    );

    // 清单里写死的 URL 先于派生地址，且官方源按实测速度排序
    let candidates = sources::download_candidates(same_version, custom);
    let race_sources = build_sources(&candidates)?;

    let partial = cache::partial_path(&dir);
    let mut last_emit = std::time::Instant::now();
    set_current_source(0);

    let outcome = race::download(
        &race_sources,
        &partial,
        // 真实包大小由 race 在第一条连接拿到 Content-Length 后自行重算预算
        None,
        |index, downloaded, total, speed| {
            // 切源时前端要知道「换了一条路」，否则进度条会莫名回退
            if index != current_source() {
                set_current_source(index);
                let _ = app.emit("update:switch-source", index + 1);
            }
            // 节流到 250ms：避免每个 chunk 一次事件把前端刷爆
            if last_emit.elapsed() >= Duration::from_millis(250) {
                last_emit = std::time::Instant::now();
                let _ = app.emit(
                    "update:progress",
                    serde_json::json!({
                        "downloaded": downloaded,
                        "total": total.unwrap_or(0),
                        // 前端没有速度也能显示，但给了体验更好
                        "bytesPerSec": if speed.is_finite() { speed } else { 0.0 },
                    }),
                );
            }
        },
        |index, bytes| {
            let update = candidates[index].clone();
            async move {
                // 验签要算 minisign + 读整包，挪到阻塞线程
                tokio::task::spawn_blocking(move || {
                    update
                        .verify(&bytes)
                        .map_err(|e| PackageDownloadError::Verify(e.to_string()))?;
                    Ok(bytes)
                })
                .await
                .map_err(|e| PackageDownloadError::Network {
                    message: e.to_string(),
                    retryable: false,
                })?
            }
        },
    )
    .await;

    let (index, bytes) = match outcome {
        Ok(v) => v,
        Err(error) => {
            // 失败的 .part 留着：同名同 id 的话下次能从断点继续
            return Err(format!("下载或校验更新失败: {error}"));
        }
    };

    // 走到这里说明已验签通过，可以落缓存了
    let update = candidates[index].clone();
    let save_path = cache::package_path(&dir);
    let meta = update.clone();
    // 缓存写盘是可选的：失败只丢「跨重启保留」能力，不该让这次更新失败。
    // 所以克隆一份字节进去，原始的留给 SESSION 立刻可安装。
    let to_persist = bytes.clone();
    let persisted = tokio::task::spawn_blocking(move || {
        cache::persist_package(&save_path, &meta.version, &meta.signature, &to_persist)
            .map_err(|e| e.to_string())
            .and_then(|()| cache::save_metadata(&save_path, &meta).map_err(|e| e.to_string()))
    })
    .await
    .map_err(|e| e.to_string())?;
    if let Err(e) = persisted {
        log::warn!("[Update] 更新包缓存失败（不影响安装）: {e}");
    }
    // 完整包已落地，续传缓存没用了
    let _ = tokio::fs::remove_file(&partial).await;

    let total = bytes.len() as u64;
    log::info!("更新包下载完成，{} 字节（源 {}）", total, index + 1);
    lock_session().staged = Some(StagedUpdate { update, bytes });
    publish(
        app,
        UpdateState {
            phase: "staged".into(),
            info: Some(info),
            downloaded: total,
            total,
            cached: false,
            ..Default::default()
        },
    );
    Ok(())
}

/// 当前正在下载第几个源。用来判断「切源」事件要不要发。
static CURRENT_SOURCE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn current_source() -> usize {
    CURRENT_SOURCE.load(Ordering::Relaxed)
}

fn set_current_source(index: usize) {
    CURRENT_SOURCE.store(index, Ordering::Relaxed);
}

/// 把 `Update` 列表转成竞速用的 `Source`：每条的请求头与包身份。
///
/// 请求头沿用插件给的（清单里可能指定了认证头），但强制 `Accept-Encoding: identity`
/// 并移除 `Range` —— 断点续传的 Range 由 `transfer` 自己按实际进度加，
/// 清单里残留的 Range 会和实际 buffer 对不上。
fn build_sources(candidates: &[Update]) -> Result<Vec<transfer::Source>, String> {
    use reqwest::header::{ACCEPT, ACCEPT_ENCODING, HeaderValue, RANGE};
    candidates
        .iter()
        .map(|update| {
            let mut headers = update.headers.clone();
            headers
                .entry(ACCEPT)
                .or_insert(HeaderValue::from_static("application/octet-stream"));
            // 压缩会让 Content-Length 与实际字节数不一致，断点续传的偏移全部失真
            headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
            headers.remove(RANGE);

            let mut client = reqwest::Client::builder()
                .user_agent(concat!("TimerBox/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(Duration::from_secs(8))
                .timeout(Duration::from_secs(180));
            if update.no_proxy {
                client = client.no_proxy();
            } else if let Some(proxy) = &update.proxy {
                client =
                    client.proxy(reqwest::Proxy::all(proxy.as_str()).map_err(|e| e.to_string())?);
            }
            let request = client
                .build()
                .map_err(|e| e.to_string())?
                .get(update.download_url.clone())
                .headers(headers);
            Ok(transfer::Source {
                request,
                id: cache::package_id(&update.version, &update.signature),
            })
        })
        .collect()
}

/// 安装已下载的更新。会先判定是否正在执行任务。
#[tauri::command]
pub fn install_update(app: AppHandle, force: bool) -> Result<(), String> {
    let Some(_flight) = SingleFlight::acquire(&IN_FLIGHT) else {
        return Err("BUSY:正在检查或下载更新".into());
    };
    {
        let state = app.state::<AppState>();
        if !force {
            match safety::probe(&state) {
                InstallDecision::Proceed => {}
                InstallDecision::Busy { task } => {
                    let name = task.unwrap_or_else(|| "定时任务".into());
                    // BUSY: 前缀是前后端的约定，前端据此给「仍要更新」
                    return Err(format!("BUSY:{name}"));
                }
            }
        }
    }

    let staged = lock_session()
        .staged
        .take()
        .ok_or("没有待安装的更新，请先下载")?;

    // 安装前再验一次：磁盘上的包可能在下载后被动过
    if let Err(e) = staged.update.verify(&staged.bytes) {
        log::error!("安装前验签失败: {e}");
        return Err(format!("更新包已损坏，请重新下载: {e}"));
    }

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

    // 没走到 restart 说明装完需要手动重启（macOS/Linux）。Windows 上 install 会自己 exit。
    // 缓存里的包已经装过了，留着只会在下次启动被 restore 出来当「待安装」。
    cache::clear(&cache::package_path(&data_dir(&app)));
    app.restart();
}

/// 取消下载。只是设置标志，真正的终止由 download 的 future 被 drop 时发生。
///
/// 路径上的 `.part` 会被保留：下一次同版本下载能从断点继续。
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
        assert!(!s.cached);
    }

    #[test]
    fn serializes_with_camel_case_for_frontend() {
        // 字段名必须与前端 TS 接口一致，否则前端读不到（会静默变成 undefined）
        let s = UpdateState {
            phase: "staged".into(),
            info: None,
            downloaded: 100,
            total: 200,
            cached: true,
            error: None,
            error_kind: Some("x".into()),
        };
        let json = serde_json::to_value(&s).unwrap();
        assert!(json.get("errorKind").is_some(), "应为 camelCase");
        assert!(json.get("error_kind").is_none(), "不应出现 snake_case");
        assert_eq!(json.get("cached").and_then(|v| v.as_bool()), Some(true));
    }

    /// 单飞闸必须在任何退出路径上释放。这是本次修的核心问题：
    /// 原实现手动 `store(false)`，中途 panic 就永久锁死，重启软件才能恢复。
    #[test]
    fn single_flight_is_released_on_panic() {
        static FLAG: AtomicBool = AtomicBool::new(false);
        let result = std::panic::catch_unwind(|| {
            let _flight = SingleFlight::acquire(&FLAG).expect("首次应拿到闸");
            panic!("模拟检查更新时 panic");
        });
        assert!(result.is_err(), "闭包应当 panic");
        assert!(
            !FLAG.load(Ordering::SeqCst),
            "panic 之后闸必须已释放，否则检查更新永久失效"
        );
        // 释放后可再次获取
        assert!(SingleFlight::acquire(&FLAG).is_some(), "闸应可再次获取");
    }

    #[test]
    fn single_flight_blocks_the_second_acquire() {
        static FLAG: AtomicBool = AtomicBool::new(false);
        let first = SingleFlight::acquire(&FLAG);
        assert!(first.is_some());
        assert!(SingleFlight::acquire(&FLAG).is_none(), "并发第二次必须被拦");
        drop(first);
        assert!(SingleFlight::acquire(&FLAG).is_some(), "释放后可再拿");
    }
}
