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
    pub package_id: String,
    pub current_version: String,
    pub body: Option<String>,
    pub date: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateState {
    /// idle | checking | available | downloading | verifying | staged | installing | ready | error
    pub phase: String,
    pub info: Option<UpdateInfo>,
    /// 已下载字节
    pub downloaded: u64,
    /// 总字节（未知时 0）
    pub total: u64,
    /// 是否复用了已下载且重新验签的包
    pub cached: bool,
    /// 下载来源由进程持有，窗口重建后仍能区分托盘预下载和手动下载。
    pub automatic: bool,
    /// 无法联网确认清单，仅凭已验签缓存恢复。
    pub offline: bool,
    /// 错误信息
    pub error: Option<String>,
    /// 错误分类码，前端据此决定「重试」还是「提示配置问题」
    pub error_kind: Option<String>,
    /// 对应下一次可重试的操作：check / download / install。
    pub error_source: Option<String>,
}

impl UpdateState {
    fn transferring(&self) -> bool {
        matches!(self.phase.as_str(), "downloading" | "verifying")
    }

    fn inherit_source(&mut self, previous: &Self) {
        // 复查清单、验签和换源都会重新发布状态，但仍属于同一次下载。
        if self.transferring() && previous.transferring() {
            self.automatic = previous.automatic;
        }
    }

    fn cancel_preload(&self, cancelled: &AtomicBool) {
        if self.automatic && self.transferring() {
            cancelled.store(true, Ordering::SeqCst);
        }
    }

    // 文件已被替换。重启超时仍允许 ready 更新错误提示，其他事件不得重置它。
    pub(super) fn accepts(&self, next: &Self) -> bool {
        self.phase != "ready" || next.phase == "ready"
    }
}

impl Default for UpdateState {
    fn default() -> Self {
        Self {
            phase: "idle".into(),
            info: None,
            downloaded: 0,
            total: 0,
            cached: false,
            automatic: false,
            offline: false,
            error: None,
            error_kind: None,
            error_source: None,
        }
    }
}

pub(super) fn lock_session() -> std::sync::MutexGuard<'static, Session> {
    // 锁毒化不该让更新永久失效：panic 后里面的数据可能不完整，但「没有待安装包」
    // 是安全的解读，用户可以重新检查一次。
    SESSION.lock().unwrap_or_else(|e| e.into_inner())
}

/// 更新状态并广播。所有阶段变化都必须走这里，避免「事件发了但状态没存」。
pub(super) fn publish(app: &AppHandle, mut state: UpdateState) {
    let mut last = LAST_STATE.lock().unwrap_or_else(|e| e.into_inner());
    if !last.accepts(&state) {
        return;
    }
    state.inherit_source(&last);
    *last = state.clone();
    drop(last);
    let _ = app.emit("update:state", state);
}

pub(crate) fn cancel_preload() {
    LAST_STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .cancel_preload(&CANCELLED);
}

#[test]
fn disabling_preload_only_cancels_automatic_transfers_across_phase_changes() {
    for automatic in [true, false] {
        let mut state = UpdateState {
            phase: "downloading".into(),
            automatic,
            ..Default::default()
        };
        for phase in ["downloading", "verifying", "downloading", "available"] {
            let mut next = UpdateState {
                phase: phase.into(),
                ..Default::default()
            };
            next.inherit_source(&state);
            let cancelled = AtomicBool::new(false);
            next.cancel_preload(&cancelled);
            let expected = automatic && phase != "available";
            assert_eq!(cancelled.load(Ordering::SeqCst), expected);
            assert_eq!(serde_json::to_value(&next).unwrap()["automatic"], expected);
            state = next;
        }
    }
}

#[tauri::command]
pub fn get_update_state() -> UpdateState {
    LAST_STATE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub(super) fn info_of(update: &Update) -> UpdateInfo {
    UpdateInfo {
        version: update.version.clone(),
        package_id: package_id(&update.version, &update.signature),
        current_version: update.current_version.clone(),
        body: update.body.clone(),
        date: update.date.map(|d| d.to_string()),
    }
}

pub(super) fn package_id(version: &str, signature: &str) -> String {
    use base64::prelude::*;
    BASE64_URL_SAFE_NO_PAD.encode(cache::package_id(version, signature))
}
