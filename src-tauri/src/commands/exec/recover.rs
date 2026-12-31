use super::*;

/// 站点会话正被别的流程占用时的结果。
pub fn busy_result(cfg: &AppConfig, connection: &str) -> CheckinResult {
    let conn = cfg.site_connections.iter().find(|c| c.id == connection);
    CheckinResult {
        site: conn
            .and_then(|c| checkin::template::resolve(cfg, &c.template))
            .map(|t| t.label)
            .unwrap_or_default(),
        template_id: conn.map(|c| c.template.clone()).unwrap_or_default(),
        template_version: 0,
        adapter_version: checkin::template::ADAPTER_VERSION.to_string(),
        login_method: conn.map(|c| c.login_method.clone()).unwrap_or_default(),
        account: conn.map(|c| c.account_label.clone()).unwrap_or_default(),
        business_day: chrono::Local::now().format("%Y-%m-%d").to_string(),
        outcome: CheckinOutcome::Deferred {
            detail: "站点会话正被占用（可能正在绑定账号），本次未提交".into(),
        },
        elapsed_ms: 0,
        balance: checkin::result::BalanceReading::default(),
        receipt_account_key: None,
        retry_after: None,
    }
}

/// 授权类问题：暂停依赖这个授权的任务，并把授权标成「需要重新授权」。
/// 返回是否改动了配置。
///
/// 任务与历史都保留。被暂停的任务 id 记在授权上，重新授权成功后原样恢复 ——
/// 模板约定的是「授权后继续定时执行」，而不是让用户挨个手动打开。
pub fn pause_tasks_for_auth(state: &AppState, connection: &str, reason: &str) -> bool {
    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let mut changed = false;
    if let Some(c) = cfg.site_connections.iter_mut().find(|c| c.id == connection)
        && c.auth_state != AUTH_NEEDS_REAUTH
    {
        c.auth_state = AUTH_NEEDS_REAUTH.into();
        changed = true;
    }
    let mut paused: Vec<String> = Vec::new();
    for t in cfg.tasks.iter_mut() {
        // 同一个授权下的任务会一个接一个撞上同一个问题，一起暂停
        if t.enabled && t.spec.checkin_ref().is_some_and(|(_, c)| c == connection) {
            t.enabled = false;
            paused.push(t.id.clone());
            changed = true;
        }
    }
    if !paused.is_empty()
        && let Some(c) = cfg.site_connections.iter_mut().find(|c| c.id == connection)
    {
        for id in paused {
            if !c.paused_tasks.contains(&id) {
                c.paused_tasks.push(id);
            }
        }
    }
    if !changed {
        return false;
    }
    if let Err(e) = config::save(&state.data_dir, &cfg) {
        log::warn!("暂停签到任务失败: {e}");
        return false;
    }
    // guard 还在手上，直接读，不能再 lock 一次
    state.sched.update_tracks(crate::app_state::tracks_of(&cfg));
    log::info!("签到任务因授权问题暂停: {reason}");
    true
}

/// 启动时处理「提交后没有回执」的签到登记。
///
/// 登记的整理（清掉从未发出的、列出悬案）在调度线程启动之前同步完成；
/// 悬案的了结可能要开浏览器回查，放到后台线程，不拖慢启动。
pub fn recover_checkins(app: &AppHandle) {
    let state = app.state::<AppState>();
    let cfg: AppConfig = state
        .config
        .lock()
        .map(|c| c.clone())
        .unwrap_or_else(|e| e.into_inner().clone());
    let pending = checkin::execute::recover(&state.data_dir, chrono::Local::now());
    if pending.is_empty() {
        return;
    }
    log::info!("启动时发现 {} 条签到结果待核实", pending.len());
    let app = app.clone();
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        // 等启动缓冲过去再动浏览器，别和刚拉起的窗口抢资源
        std::thread::sleep(Duration::from_secs(3));
        for rec in pending {
            let conn_id =
                checkin::ledger::parse_biz_key(&rec.biz_key).and_then(|(site, account, _, _)| {
                    cfg.site_connections
                        .iter()
                        .find(|c| c.template == site && c.account_id == account)
                        .map(|c| c.id.clone())
                });
            let Some(conn_id) = conn_id else {
                continue;
            };
            let lock = state.profile_lock(&conn_id);
            // 与手动/定时执行互斥
            let _run = state.run_lock.lock().unwrap_or_else(|e| e.into_inner());
            // 拿到执行锁之后再安装就插不进来了；但安装可能恰好先一步立起标记
            if state.installing.load(Ordering::SeqCst) {
                log::info!("正在安装更新，剩下的签到核实留到下次启动");
                break;
            }
            let _running = mark_running(&app, &state, &rec.instance, "签到结果核实", "recover");
            // 等不到会话锁就不动浏览器：没有锁的回查会和绑定/执行抢同一个配置目录。
            // 这条登记留待下次运行该任务时由 `verify_unresolved` 了结。
            let Some(_lease) = try_acquire(&lock, Duration::from_secs(5)) else {
                log::info!("站点会话正被占用，跳过一条签到结果核实");
                continue;
            };
            let Some(res) = checkin::execute::resolve_recovery(
                &cfg,
                &state.data_dir,
                &rec,
                chrono::Local::now(),
            ) else {
                continue;
            };
            let task_name = cfg
                .tasks
                .iter()
                .find(|t| t.id == res.task_id)
                .map(|t| t.name.clone())
                .unwrap_or_else(|| res.result.site.clone());
            let mut record =
                run_log::make_checkin_record(&res.task_id, &task_name, "重启核实", &res.result);
            record.connection_id = Some(conn_id);
            let _ = run_log::append(&state.data_dir, record);
            // 重启核实本来就说明上一次没拿到回执，无论结论如何都该让用户知道
            if !res.result.outcome.is_success() {
                crate::notify::checkin(&app, &res.result, "重启核实");
            }
        }
    });
}
