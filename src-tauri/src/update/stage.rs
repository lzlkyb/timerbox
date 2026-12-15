use super::*;

pub(super) fn data_dir(app: &AppHandle) -> PathBuf {
    app.state::<AppState>().data_dir.clone()
}

/// 检查失败时给用户看的错误文案（同时写进状态与命令错误）。
///
/// 只回分类码的话，界面上会显示成「检查更新失败： network」。细节留在日志里。
pub(super) fn check_failure(kind: &str) -> String {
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

impl Session {
    pub(super) fn active(&self) -> bool {
        self.latest
            .as_ref()
            .is_some_and(|info| eligible(&info.version))
    }
}

const STALE: &str = "版本要求已变化，请重新检查更新";

pub(super) fn stale(app: &AppHandle, session: &mut Session) -> String {
    session.latest = None;
    session.staged = None;
    if get_update_state().error_kind.as_deref() != Some("stale") {
        publish(app, failed_state(STALE, "stale", None));
    }
    STALE.into()
}

/// 策略刷新不占下载的单飞闸。先移除旧身份，随后到来的进度和验签结果才会被拒绝。
pub(super) fn invalidate(
    session: &mut Session,
    dir: &std::path::Path,
    phase: &str,
    allowed: impl Fn(&str) -> bool,
    cancelled: &AtomicBool,
) -> Option<UpdateState> {
    let path = cache::package_path(dir);
    if let Some(raw) = cache::read_metadata(&path)
        && raw["version"].as_str().is_none_or(|v| !allowed(v))
    {
        cache::clear_package(&path);
    }
    if session
        .staged
        .as_ref()
        .is_some_and(|s| !allowed(&s.update.version))
    {
        session.staged = None;
    }
    if allowed(&session.latest.as_ref()?.version) {
        return None;
    }
    session.latest = None;
    if phase == "downloading" || phase == "verifying" {
        cancelled.store(true, Ordering::SeqCst);
        let _ = std::fs::remove_file(cache::partial_path(dir));
    }
    // 安装线程自行做最后判定；已替换的应用只能重启。检查中的新清单仍可能合规。
    if matches!(phase, "installing" | "ready" | "checking") {
        return None;
    }
    Some(failed_state(STALE, "stale", None))
}

pub(super) fn staged_state(session: &Session) -> Option<UpdateState> {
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

pub(super) fn stage(
    app: &AppHandle,
    session: &mut Session,
    staged: StagedUpdate,
    cached: bool,
    offline: bool,
) {
    session.latest = Some(info_of(&staged.update));
    session.staged = Some(staged);
    let mut state = staged_state(session).expect("刚设置待安装包");
    state.cached = cached;
    state.offline = offline;
    publish(app, state);
}

pub(super) fn verifying(info: UpdateInfo, size: u64) -> UpdateState {
    UpdateState {
        phase: "verifying".into(),
        info: Some(info),
        downloaded: size,
        total: size,
        ..Default::default()
    }
}

pub(super) enum Candidate {
    None,
    Available,
    Download(Vec<Update>, bool),
}

pub(super) struct Request<'a> {
    pub version: Option<&'a str>,
    pub expected: Option<&'a UpdateInfo>,
}

impl Request<'_> {
    pub(super) fn matches(&self, info: &UpdateInfo) -> bool {
        self.version.is_none_or(|v| v == info.version)
            && self
                .expected
                .is_none_or(|old| old.package_id == info.package_id)
    }
}

/// 清单明确返回无更新时不能复活缓存。清单错误也不能被解释为断网。
pub(super) fn target_of<T>(
    remote: Result<Option<T>, &'static str>,
    memory: Option<T>,
    disk: Option<T>,
) -> Result<Option<T>, &'static str> {
    match remote {
        Err(kind @ ("network" | "timeout" | "http")) => memory.or(disk).map(Some).ok_or(kind),
        other => other,
    }
}

fn disk_candidate(app: &AppHandle, path: &std::path::Path) -> Option<Update> {
    let raw = cache::read_metadata(path)?;
    app.updater_builder()
        .build()
        .ok()?
        .restore_update(raw)
        .ok()?
}

/// 内存、磁盘使用同一个清单判定。只有通信失败才允许离线恢复，撤回不能走回退路径。
pub(super) async fn reconcile(
    app: &AppHandle,
    result: Result<(Vec<Update>, bool), sources::CheckError>,
    request: Option<Request<'_>>,
) -> Result<Candidate, String> {
    let dir = data_dir(app);
    let path = cache::package_path(&dir);
    cache::cleanup_orphans(&dir);
    let memory = lock_session().staged.take();
    let disk = disk_candidate(app, &path);
    let offline = result.is_err();
    let remote = result
        .as_ref()
        .map(|(updates, _)| updates.first())
        .map_err(|e| e.1);
    let target = target_of(remote, memory.as_ref().map(|s| &s.update), disk.as_ref())
        .map_err(|kind| check_error(app, kind))?;
    let Some(target) = target else {
        *lock_session() = Session::default();
        cache::clear(&path);
        if request.is_some() {
            let message = "该版本已撤回，请重新检查更新";
            publish(app, failed_state(message, "up-to-date", None));
            return Err(message.into());
        }
        publish(app, UpdateState::default());
        return Ok(Candidate::None);
    };
    let info = info_of(target);
    let signature = target.signature.clone();
    let version = target.version.clone();
    let matches = |u: &Update| u.version == version && u.signature == signature;
    let memory = memory.filter(|m| matches(&m.update));
    let disk = disk.filter(matches);
    if disk.is_none() {
        cache::clear_package(&path);
    }
    {
        let mut session = lock_session();
        if !eligible(&info.version) {
            cache::clear(&path);
            return Err(stale(app, &mut session));
        }
        session.latest = Some(info.clone());
        if request.as_ref().is_some_and(|r| !r.matches(&info)) {
            let message = "更新包已变化，请重新检查并确认";
            publish(app, failed_state(message, "stale", Some(info)));
            return Err(message.into());
        }
    }
    if memory.is_some() || disk.is_some() {
        let restored = restore(app, &path, memory, disk).await;
        let mut session = lock_session();
        if !session.active() {
            return Err(stale(app, &mut session));
        }
        if let Some(staged) = restored {
            stage(app, &mut session, staged, true, offline);
            return Ok(Candidate::Available);
        }
        cache::clear_package(&path);
        if offline {
            let message = "缓存更新包校验失败，请重新下载";
            publish(app, failed_state(message, "signature", Some(info)));
            return Err(message.into());
        }
    }
    let mut session = lock_session();
    if !session.active() {
        return Err(stale(app, &mut session));
    }
    let downloading = request.is_some();
    publish(
        app,
        UpdateState {
            phase: if downloading {
                "downloading"
            } else {
                "available"
            }
            .into(),
            info: Some(info),
            ..Default::default()
        },
    );
    if downloading {
        // 同版换签的镜像绝不能成为失败后自动接管的备用源。
        let (mut updates, custom) = result.map_err(|(_, kind)| check_error(app, kind))?;
        updates.retain(matches);
        return Ok(Candidate::Download(updates, custom));
    }
    Ok(Candidate::Available)
}

async fn restore(
    app: &AppHandle,
    path: &std::path::Path,
    memory: Option<StagedUpdate>,
    disk: Option<Update>,
) -> Option<StagedUpdate> {
    // 从文件读取的包必须使用 restore_update 构建的 Update，它还要求版本受签名保护。
    tokio::task::spawn_blocking({
        let app = app.clone();
        let path = path.to_owned();
        move || {
            if let Some(staged) = memory {
                if !begin_verify(&app, &staged.update, staged.bytes.len()) {
                    return None;
                }
                if staged.update.verify(&staged.bytes).is_ok() {
                    return Some(staged);
                }
            }
            let update = disk?;
            let bytes =
                cache::cached_package(&path, &update.version, &update.signature, |bytes| {
                    begin_verify(&app, &update, bytes.len()) && update.verify(bytes).is_ok()
                })?;
            Some(StagedUpdate { update, bytes })
        }
    })
    .await
    .ok()
    .flatten()
}

fn check_error(app: &AppHandle, kind: &str) -> String {
    log::warn!("检查更新失败（{kind}）");
    let message = check_failure(kind);
    publish(
        app,
        UpdateState {
            error_source: Some("check".into()),
            ..failed_state(&message, kind, None)
        },
    );
    message
}

pub(super) fn begin_verify(app: &AppHandle, update: &Update, size: usize) -> bool {
    let session = lock_session();
    if !session.active() {
        return false;
    }
    publish(app, verifying(info_of(update), size as u64));
    true
}

pub(super) fn failed_state(message: &str, kind: &str, info: Option<UpdateInfo>) -> UpdateState {
    UpdateState {
        phase: "error".into(),
        error: Some(message.into()),
        error_kind: Some(kind.into()),
        error_source: Some(
            match kind {
                "install" => "install",
                "stale" | "up-to-date" => "check",
                _ => "download",
            }
            .into(),
        ),
        info,
        ..Default::default()
    }
}
