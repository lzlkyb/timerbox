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
mod download;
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

/// 检查失败时给用户看的错误文案（同时写进状态与命令错误）。
///
/// 只回分类码的话，界面上会显示成「检查更新失败： network」。细节留在日志里。
fn check_failure(kind: &str) -> String {
    let label = match kind {
        "network" => "网络连接失败",
        "timeout" => "连接更新源超时",
        "http" => "更新源返回了错误",
        "config" => "更新源配置有误",
        "manifest" => "更新清单格式有误",
        "signature" => "签名校验失败",
        "unsupported" => "当前系统或架构不支持自动更新",
        _ => "原因未知",
    };
    format!("检查更新失败：{label}")
}

/// 把包放进「待安装」并通知界面。
fn stage(app: &AppHandle, staged: StagedUpdate, cached: bool) {
    let info = info_of(&staged.update);
    let total = staged.bytes.len() as u64;
    log::info!("更新包 {} 已就绪（{} 字节）", info.version, total);
    lock_session().staged = Some(staged);
    publish(
        app,
        UpdateState {
            phase: "staged".into(),
            info: Some(info),
            downloaded: total,
            total,
            cached,
            ..Default::default()
        },
    );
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

fn staged_state() -> Option<UpdateState> {
    let session = lock_session();
    let staged = session.staged.as_ref()?;
    let total = staged.bytes.len() as u64;
    Some(UpdateState {
        phase: "staged".into(),
        info: Some(info_of(&staged.update)),
        downloaded: total,
        total,
        ..Default::default()
    })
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

fn failed_state(message: &str, kind: &str, info: Option<UpdateInfo>) -> UpdateState {
    UpdateState {
        phase: "error".into(),
        error: Some(message.into()),
        error_kind: Some(kind.into()),
        info,
        ..Default::default()
    }
}

/// 安装已下载的更新。
///
/// **必须立刻返回，不能在这里跑安装器。** 这个命令是同步的、跑在主线程上：
/// 安装器一启动就可能阻塞几十秒（等 UAC、等杀软、等文件替换），期间全部 IPC
/// 排队，窗口冻结 —— 而前端此时已经切到「正在安装」、没有可点的按钮，用户
/// 除了强杀进程没有别的出路。所以这里只做判定，真正的验签与安装挪到
/// 后台线程（与 `run_task` 同一条纪律）。
///
/// 判定与「立起安装中标记」一步完成（见 `safety::arm`）：有任务在跑或有账号
/// 绑定在进行时返回 `BUSY:分类:名称`，由用户决定要不要中断。
#[tauri::command]
pub fn install_update(app: AppHandle, force: bool) -> Result<(), String> {
    let Some(flight) = SingleFlight::acquire(&IN_FLIGHT) else {
        return Err("BUSY:other:正在检查或下载更新".into());
    };
    let state = app.state::<AppState>();
    // BUSY: 前缀是前后端的约定，前端据此给「仍要更新」
    let armed = safety::arm(&state, force).map_err(|busy| busy.busy_message())?;

    let staged = lock_session()
        .staged
        .take()
        .ok_or("没有待安装的更新，请先下载")?;

    // 先告诉前端「开始装了」，再交给后台线程。装好这一步前端就该显示进度了，
    // 不能等 install 返回才发 —— 那时进程可能已经不在了。
    publish(
        &app,
        UpdateState {
            phase: "installing".into(),
            info: Some(info_of(&staged.update)),
            ..Default::default()
        },
    );

    std::thread::spawn(move || {
        // 单飞闸跟着线程走：线程结束（含失败返回）才释放，期间不会有第二个安装进来。
        // `armed` 同理：安装失败返回时放倒「安装中」标记，任务恢复可执行。
        let _flight = flight;
        let _armed = armed;
        run_install(app, staged);
    });
    Ok(())
}

/// 后台线程里真正做的事：验签 → 安装 → 失败回写。
fn run_install(app: AppHandle, staged: StagedUpdate) {
    // 安装前再验一次：磁盘上的包可能在下载后被动过
    if let Err(e) = staged.update.verify(&staged.bytes) {
        log::error!("安装前验签失败: {e}");
        cache::clear(&cache::package_path(&data_dir(&app)));
        let message = format!("更新包已损坏，请重新下载: {e}");
        publish(
            &app,
            failed_state(&message, "signature", Some(info_of(&staged.update))),
        );
        return;
    }

    log::warn!("开始安装更新 {}，进程即将退出", staged.update.version);
    if let Err(error) = staged.update.install(&staged.bytes) {
        let message = format!("安装失败: {error}");
        let info = info_of(&staged.update);
        // 安装器失败不是包失效，保留已验证的内存包以便重新检查后重试。
        lock_session().staged = Some(staged);
        publish(&app, failed_state(&message, "install", Some(info)));
        return;
    }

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

/// 强制更新遮罩的逃生口：策略误伤时至少能退出软件，而不是卡死。
#[tauri::command]
pub fn quit_app(app: AppHandle) {
    if let Some(state) = app.try_state::<AppState>() {
        state.quitting.store(true, Ordering::SeqCst);
    }
    log::warn!("用户从更新遮罩退出 TimerBox");
    app.exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installation_failure_is_retryable_error_not_installing() {
        let state = failed_state("安装器被拒绝", "install", None);
        assert_eq!(state.phase, "error");
        assert_eq!(state.error_kind.as_deref(), Some("install"));
        assert_eq!(state.error.as_deref(), Some("安装器被拒绝"));
    }

    #[test]
    fn update_commands_are_registered() {
        let lib = include_str!("../lib.rs");
        let registered = lib
            .split(".invoke_handler(tauri::generate_handler![")
            .nth(1)
            .expect("必须注册 Tauri 命令")
            .split("])")
            .next()
            .unwrap();
        for name in [
            "check_update",
            "download_update",
            "install_update",
            "cancel_download",
            "get_update_state",
            "update_policy_verdict",
            "quit_app",
        ] {
            assert!(
                registered
                    .lines()
                    .any(|line| line.trim() == format!("update::{name},")),
                "更新命令漏注册: {name}"
            );
        }
    }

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
