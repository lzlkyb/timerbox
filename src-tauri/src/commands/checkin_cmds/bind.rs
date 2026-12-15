use super::*;

/// 打开专用浏览器窗口，由用户完成站点登录。结果通过 `site-bind-complete` 事件回来。
///
/// - `connection` 给值：给这个已有授权重新登录（必须登录成同一个账号）；
/// - `task` 给值：绑定成功后把这个任务指向新的授权（被应用暂停的才恢复启用）
///   （从任务的「绑定账号 / 重新授权」入口进来时用）；
/// - `new_task` 给真：绑定成功的同时新建一个引用这次授权的签到任务。
///   任务由后端建，不由界面收到事件后再建 —— 绑定要等用户最多十分钟，这期间
///   主窗口可能被关掉，事件没人收，授权建好了却没有任务。
/// - `origin` 给值：用模板声明的这个站点入口（主域名或备用域名）。不给时沿用
///   这个授权上次的入口，首次绑定用主域名。
#[tauri::command]
// 参数与前端调用一一对应，拆成结构体会让前端多一层包装，收益不大
#[allow(clippy::too_many_arguments)]
pub fn start_site_bind(
    app: AppHandle,
    state: State<AppState>,
    template: String,
    method: String,
    connection: Option<String>,
    task: Option<String>,
    new_task: Option<bool>,
    origin: Option<String>,
    plan: Option<crate::commands::TaskCreatePlan>,
) -> Result<(), String> {
    // 用户添加的站点模板在配置里：读一眼就放锁，后面还有别的地方要拿它
    let tpl = {
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        template::resolve(&cfg, &template)
    }
    .ok_or_else(|| format!("未知签到模板: {template}"))?;
    if tpl.method(&method).is_none() {
        return Err(format!("{} 不支持登录方式 {method}", tpl.label));
    }
    let create_task = new_task.unwrap_or(false);
    if let Some(plan) = &plan {
        if !create_task {
            return Err("绑定已有任务时不能替换原计划".into());
        }
        plan.validate()?;
    }
    if create_task && (connection.is_some() || task.is_some()) {
        return Err("新建任务的绑定不能同时指定已有的授权或任务".into());
    }
    // 参数在开浏览器之前校验完，免得窗口弹出来才发现配不上
    let reauth = match &connection {
        Some(id) => Some(
            state
                .config
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .site_connections
                .iter()
                .find(|c| c.id == id.as_str() && c.template == tpl.id)
                .cloned()
                .ok_or("站点授权不存在，或不属于这个签到模板")?,
        ),
        None => None,
    };
    if let Some(task_id) = &task {
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        let valid = cfg.tasks.iter().any(|t| {
            t.id == task_id.as_str() && (t.spec.checkin_ref().is_some_and(|(tp, _)| tp == tpl.id)
                || (connection.is_none() && !t.cloud && matches!(&t.spec, TaskSpec::ManualCheckin { site, .. } if tpl.reminder_id() == Some(site.as_str()))))
        });
        if !valid {
            return Err("任务不存在，或不是这个站点的签到任务".into());
        }
    }
    // 站点入口：没选时沿用这个授权上次的入口 —— 会话是按域名存的，重新登录
    // 要落在同一个域名上才接得上；首次绑定用主入口
    let chosen = origin.unwrap_or_default();
    let chosen = if chosen.is_empty() {
        reauth
            .as_ref()
            .map(|c| c.origin.clone())
            .unwrap_or_default()
    } else {
        chosen
    };
    let Some(entry) = tpl.entry_for(&chosen) else {
        return Err(format!(
            "{} 没有声明站点入口 {chosen}，请换一个入口",
            tpl.label
        ));
    };
    let origin = entry.to_string();
    {
        // 同一时刻只允许一个绑定：两个窗口抢同一个站点，谁也说不清登录的是哪个。
        // 「正在安装更新」也在这把锁底下看：更新安装的判定与本处的写入互斥
        // （见 `update::safety`），谁先拿到谁定 —— 不会出现判定说没有绑定、
        // 转头窗口就弹出来的情况。
        let mut b = state.bind.lock().unwrap_or_else(|e| e.into_inner());
        if state.installing.load(Ordering::SeqCst) {
            return Err("正在安装更新，请重启后再绑定账号".into());
        }
        if b.is_some() {
            return Err("已有账号绑定正在进行".into());
        }
        *b = Some(BindProgress {
            template: tpl.id.clone(),
            site: tpl.label.clone(),
            reauth: reauth.is_some(),
        });
    }
    state.bind_cancel.store(false, Ordering::SeqCst);

    let conn_id = reauth
        .as_ref()
        .map(|c| c.id.clone())
        .unwrap_or_else(|| format!("conn-{}", uuid::Uuid::new_v4().simple()));
    let cancel = Arc::clone(&state.bind_cancel);
    let job = BindJob {
        tpl,
        method,
        origin,
        reauth,
        task,
        create_task,
        plan,
    };
    let app = app.clone();
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let result = run_bind(&app, &state, &job, &conn_id, &cancel);
        // 必须清掉：留着的话界面一直停在「绑定中」，更新安装也会一直判忙碌
        *state.bind.lock().unwrap_or_else(|e| e.into_inner()) = None;
        // 新建的任务 id 要带回给界面；从任务卡片进来的，带回的就是那个任务
        let created = result
            .as_ref()
            .ok()
            .and_then(|(_, _, created)| created.clone());
        let task = job.task.clone().or(created);
        let payload = match &result {
            Ok((ok, receipt, _)) => json!({
                "ok": true,
                "template": job.tpl.id,
                "site": job.tpl.label,
                "origin": job.origin,
                "connection": conn_id,
                "account": ok.account_label,
                "login_method": ok.login_method,
                "captured": ok.captured,
                "receipt": receipt,
                "reauth": job.reauth.is_some(),
                "task": task,
                "created": job.create_task,
            }),
            Err(e) => json!({
                "ok": false,
                "error": e,
                "template": job.tpl.id,
                "site": job.tpl.label,
                "origin": job.origin,
                "reauth": job.reauth.is_some(),
                "task": task,
            }),
        };
        let _ = app.emit("site-bind-complete", payload);
    });
    Ok(())
}

/// 一次绑定：参数在开浏览器之前校验完，装进这里交给后台线程。
pub(super) struct BindJob {
    /// 模板带在身上：用户添加的站点模板在配置里，线程里不再回头查注册表
    pub(super) tpl: SiteTemplate,
    /// 用户在界面上选的登录方式
    pub(super) method: String,
    /// 这次打开的站点入口：模板声明的等价域名之一，已经核对过
    pub(super) origin: String,
    /// 重新授权：必须登录成同一个账号
    pub(super) reauth: Option<crate::config::SiteConnection>,
    /// 绑定成功后把这个任务指向新的授权
    pub(super) task: Option<String>,
    /// 绑定成功的同时新建一个引用这次授权的签到任务
    pub(super) create_task: bool,
    pub(super) plan: Option<crate::commands::TaskCreatePlan>,
}

/// 绑定的主体：等用户登录 → 写入授权记录 → 把这次登录的结果记进登记与日志。
pub(super) fn run_bind(
    app: &AppHandle,
    state: &AppState,
    job: &BindJob,
    conn_id: &str,
    cancel: &AtomicBool,
) -> Result<(BindSuccess, CheckinOutcome, Option<String>), String> {
    let profile_dir = browser::profile_dir(&state.data_dir, conn_id);
    let lock = state.profile_lock(conn_id);
    let _lease = try_acquire(&lock, Duration::from_secs(30))
        .ok_or("站点会话正被占用（可能正在执行签到），请稍后再试")?;

    // 这里**不**提前留配置快照：绑定要等用户最多十分钟，这期间配置可能已经被
    // 改过。写授权记录时重新读最新配置（见 `save_connection`）。
    let bound = bind(&mut BindOptions {
        tpl: &job.tpl,
        origin: job.origin.clone(),
        profile_dir: &profile_dir,
        method_id: job.method.clone(),
        reauth_for: job.reauth.as_ref(),
        cancel,
        // 给人留足时间：填验证码、掏手机扫码都可能要好几分钟
        timeout: crate::checkin::bind::BIND_TIMEOUT,
        headless: false,
        // 登录由用户在窗口里完成，应用不代替用户操作
        on_ready: None,
        // 生产必须跟随系统代理：很多用户只能靠代理打开站点
        no_proxy: false,
    });
    if bound.is_err() && job.reauth.is_none() {
        // 首次绑定没有成功：这个配置目录是刚为它建的，里面只可能有输了一半的
        // 登录，留着只会占地方。重新授权失败时不动 —— 目录里是还能用的旧会话。
        if let Err(e) = browser::remove_profile(&state.data_dir, conn_id) {
            log::warn!("绑定未成功，清理浏览器配置目录失败: {e}");
        }
    }
    let ok = bound?;

    // 浏览器已经关掉，会话锁可以放了：下面要拿执行锁，而锁的顺序是
    // 执行锁 → 会话锁。拿着会话锁去等执行锁会和一个正在跑的签到互相干等。
    drop(_lease);
    let receipt = ok.receipt.clone();
    // 这次绑定会顶掉哪些旧授权（同一个账号重新登录成功时旧连接让位），其中哪些的
    // 任务由云端执行。要在写授权记录**之前**看：写完旧连接就不在列表里了。
    let replaced: Vec<String> = {
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.site_connections
            .iter()
            .filter(|c| {
                c.id != conn_id && c.template == job.tpl.id && c.account_id == ok.account_id
            })
            .filter(|c| {
                cfg.tasks
                    .iter()
                    .any(|t| t.cloud && t.spec.checkin_ref().is_some_and(|(_, used)| used == c.id))
            })
            .map(|c| c.id.clone())
            .collect()
    };
    let (conn, created) = match save_connection(state, job, &ok, conn_id) {
        Ok(saved) => saved,
        Err(e) => {
            // 授权记录没写成。第一次绑定留下的浏览器目录里是刚登录的会话，而
            // 连接 id 每次绑定都是新的，没有记录引用它，以后谁也不会来清理
            if job.reauth.is_none()
                && let Err(err) = browser::remove_profile(&state.data_dir, conn_id)
            {
                log::warn!("授权记录没写成，浏览器配置目录也没删掉，会话可能还在磁盘上: {err}");
            }
            return Err(e);
        }
    };
    // 可能恢复了被暂停的任务，下次执行时间随之变化
    refresh_tray_title(app);
    // 这个授权下有任务由云端执行时，把刚登录的新会话交给云端（重新授权多半正是因为
    // 旧会话失效了）；被顶掉的旧授权，它们的凭据一并收走。另起线程，不拖慢绑定收尾
    crate::cloud::creds::after_bind(app.clone(), conn_id.to_string(), replaced);

    // 绑定这次登录可能已经领了当天的额度：写进登记，当天的自动重登据此跳过；
    // 也写一条运行记录，让「首次绑定就到账」在日志里对得上。
    // 登记是「读出 → 改 → 写回」，与正在执行的签到共用同一个文件：必须排在
    // 执行锁后面，否则两边同时写会丢掉其中一边。
    let _run = state.run_lock.lock().unwrap_or_else(|e| e.into_inner());
    crate::checkin::execute::record_binding(
        &state.data_dir,
        &job.tpl,
        &conn,
        &receipt,
        chrono::Local::now(),
    );
    let result = CheckinResult {
        site: job.tpl.label.clone(),
        template_id: job.tpl.id.clone(),
        template_version: job.tpl.version,
        adapter_version: ADAPTER_VERSION.to_string(),
        login_method: ok.login_method.clone(),
        account: ok.account_label.clone(),
        business_day: chrono::Local::now().format("%Y-%m-%d").to_string(),
        outcome: receipt.clone(),
        elapsed_ms: 0,
        balance: crate::checkin::result::BalanceReading::default(),
        retry_after: None,
    };
    // 从「新建签到任务」进来的，这次登录记在新建的那个任务名下
    let task_id = job
        .task
        .as_deref()
        .or(created.as_deref())
        .unwrap_or("__bind__")
        .to_string();
    let record = crate::run_log::make_checkin_record(
        &task_id,
        &format!("{} 账号绑定", job.tpl.label),
        "绑定",
        &result,
    );
    let _ = crate::run_log::append(&state.data_dir, record);
    Ok((ok, receipt, created))
}
