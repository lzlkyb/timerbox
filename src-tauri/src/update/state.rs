use super::*;

/// RAII 单飞闸。
///
/// 拿不到就返回 `None`，调用方立刻返回「忙」——不在启动路径上排队等另一个检查。
/// `Drop` 保证任何退出路径（含 panic 展开）都会释放。
pub struct SingleFlight(&'static AtomicBool);

impl SingleFlight {
    pub(super) fn acquire(flag: &'static AtomicBool) -> Option<Self> {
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
pub(super) struct Session {
    /// 待安装的更新（已下载校验完成，或从磁盘缓存恢复）
    pub(super) staged: Option<StagedUpdate>,
    /// 最近一次检查到的版本信息，供界面显示
    pub(super) latest: Option<UpdateInfo>,
}

pub(super) struct StagedUpdate {
    pub(super) update: Update,
    pub(super) bytes: Vec<u8>,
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

pub(super) fn lock_session() -> std::sync::MutexGuard<'static, Session> {
    // 锁毒化不该让更新永久失效：panic 后里面的数据可能不完整，但「没有待安装包」
    // 是安全的解读，用户可以重新检查一次。
    SESSION.lock().unwrap_or_else(|e| e.into_inner())
}

/// 更新状态并广播。所有阶段变化都必须走这里，避免「事件发了但状态没存」。
pub(super) fn publish(app: &AppHandle, state: UpdateState) {
    *LAST_STATE.lock().unwrap_or_else(|e| e.into_inner()) = state.clone();
    let _ = app.emit("update:state", state);
}

#[tauri::command]
pub fn get_update_state() -> UpdateState {
    LAST_STATE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub(super) fn info_of(update: &Update) -> UpdateInfo {
    UpdateInfo {
        version: update.version.clone(),
        current_version: update.current_version.clone(),
        body: update.body.clone(),
        date: update.date.map(|d| d.to_string()),
    }
}
