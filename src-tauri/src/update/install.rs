use super::*;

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
pub fn install_update(
    app: AppHandle,
    version: String,
    package_id: String,
    confirmed: Option<String>,
) -> Result<(), String> {
    let Some(flight) = SingleFlight::acquire(&IN_FLIGHT) else {
        return Err("正在处理其他更新操作，请稍后再试".into());
    };
    // 同版本重新发布也可能换包，必须再次取得对新包的确认。
    let displayed = lock_session().staged.as_ref().map(|s| info_of(&s.update));
    if !displayed.is_some_and(|info| matches_target(&info, &version, &package_id))
        || !eligible(&version)
    {
        return Err("待安装版本已变化，请重新检查更新".into());
    }
    let state = app.state::<AppState>();
    // BUSY: 前缀是前后端的约定，前端据此给「仍要更新」
    let armed = safety::arm(&state, confirmed.as_deref()).map_err(|busy| busy.busy_message())?;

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

fn matches_target(info: &UpdateInfo, version: &str, package_id: &str) -> bool {
    info.version == version && !package_id.is_empty() && info.package_id == package_id
}

/// 后台线程里真正做的事：验签 → 安装 → 失败回写。
pub(super) fn run_install(app: AppHandle, staged: StagedUpdate) {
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

    if !eligible(&staged.update.version) {
        publish(
            &app,
            failed_state("版本要求已变化，请重新检查", "stale", None),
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
    publish(
        &app,
        UpdateState {
            phase: "ready".into(),
            info: Some(info_of(&staged.update)),
            ..Default::default()
        },
    );
    request_restart(&app);
}

// 只有替换成功后才能再次请求重启。超时后保留 ready，绝不能重装一次。
fn request_restart(app: &AppHandle) {
    let state = app.state::<AppState>();
    state.quitting.store(true, Ordering::SeqCst);
    app.request_restart();
    std::thread::sleep(Duration::from_secs(8));
    state.quitting.store(false, Ordering::SeqCst);
    let mut ready = get_update_state();
    ready.error = Some("软件未能自动重启，请重试或退出后手动打开。".into());
    publish(app, ready);
}

#[tauri::command]
pub fn restart_update(app: AppHandle, confirmed: Option<String>) -> Result<(), String> {
    let flight = SingleFlight::acquire(&IN_FLIGHT).ok_or("正在处理更新，请稍后再试")?;
    let mut ready = get_update_state();
    if ready.phase != "ready" {
        return Err("尚未完成安装".into());
    }
    let armed = safety::arm(&app.state::<AppState>(), confirmed.as_deref())
        .map_err(|busy| busy.busy_message())?;
    ready.error = None;
    publish(&app, ready);
    std::thread::spawn(move || {
        let _flight = flight;
        let _armed = armed;
        request_restart(&app);
    });
    Ok(())
}

#[test]
fn same_version_republished_requires_new_confirmation() {
    let info = UpdateInfo {
        version: "1.2.0".into(),
        current_version: "1.0.0".into(),
        package_id: "new".into(),
        date: None,
        body: None,
    };
    assert!(matches_target(&info, "1.2.0", "new"));
    assert!(!matches_target(&info, "1.2.0", "old"));
    assert!(!matches_target(&info, "1.1.0", "new"));
}

/// 取消下载。只是设置标志，真正的终止由 download 的 future 被 drop 时发生。
///
/// 路径上的 `.part` 会被保留：下一次同版本下载能从断点继续。
#[tauri::command]
pub fn cancel_download() {
    CANCELLED.store(true, Ordering::SeqCst);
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
