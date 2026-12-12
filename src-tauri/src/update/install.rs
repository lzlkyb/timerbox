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

/// 强制更新遮罩的逃生口：策略误伤时至少能退出软件，而不是卡死。
#[tauri::command]
pub fn quit_app(app: AppHandle) {
    if let Some(state) = app.try_state::<AppState>() {
        state.quitting.store(true, Ordering::SeqCst);
    }
    log::warn!("用户从更新遮罩退出 TimerBox");
    app.exit(0);
}
