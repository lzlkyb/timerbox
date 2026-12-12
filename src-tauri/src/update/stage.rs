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

/// 把包放进「待安装」并通知界面。
pub(super) fn stage(app: &AppHandle, staged: StagedUpdate, cached: bool) {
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

pub(super) fn staged_state() -> Option<UpdateState> {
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

pub(super) fn failed_state(message: &str, kind: &str, info: Option<UpdateInfo>) -> UpdateState {
    UpdateState {
        phase: "error".into(),
        error: Some(message.into()),
        error_kind: Some(kind.into()),
        info,
        ..Default::default()
    }
}
