use super::*;

/// 站点任务的模板与授权。
pub(super) fn site_of<'a>(
    cfg: &'a AppConfig,
    task: &TaskConfig,
) -> Result<(SiteTemplate, &'a SiteConnection), String> {
    let TaskSpec::SiteCheckin {
        template,
        connection,
    } = &task.spec
    else {
        return Err("这不是站点签到任务".into());
    };
    let tpl =
        template::resolve(cfg, template).ok_or_else(|| format!("找不到签到模板 {template}"))?;
    let conn = cfg
        .site_connections
        .iter()
        .find(|c| c.id == *connection)
        .ok_or("这个任务还没有绑定站点账号，先绑定再开启云端执行")?;
    Ok((tpl, conn))
}

/// 站点任务的凭据：当前会话的 Cookie、站点账号 id，以及云端照着做的接口与字段。
///
/// 用绑定时那个浏览器配置目录开一次**无头**浏览器，打开模板声明的签到页，在页面里
/// 读一次登录态接口：必须 `success == true`，且账号就是绑定的那个。确认无误后经 CDP
/// 读出站点入口上适用的 Cookie（见 [`Flow::cookies`]）。
///
/// **调用方必须先拿住这个授权的会话锁**（`AppState::profile_lock`）：同一个配置目录
/// 同一时刻只能有一个浏览器进程。返回值含明文会话，只该交给上传那一步。
///
/// [`Flow::cookies`]: crate::checkin::browser::Flow::cookies
pub fn site_payload(data_dir: &Path, cfg: &AppConfig, task: &TaskConfig) -> Result<Value, String> {
    let (tpl, conn) = site_of(cfg, task)?;
    let Action::Click {
        action_api,
        receipt_field,
        status,
        ..
    } = &tpl.action
    else {
        return Err("这个站点的签到方式不能由云端执行".into());
    };
    // 云端要求用户 id 是数字（New API 一族的 `id`）
    let user_id: i64 = conn
        .account_id
        .trim()
        .parse()
        .map_err(|_| "站点账号标识不是数字，云端用不了这个会话".to_string())?;

    let input = RunInput {
        tpl: &tpl,
        conn,
        profile_dir: browser::profile_dir(data_dir, &conn.id),
        headless: true,
        // 凭据导出读会话，不点按钮：这里无需短超时
        button_timeout: None,
    };
    // 会话是按域名存的：用绑定时选定的那个入口，云端也只访问它
    let entry = tpl.origin_for(&conn.origin).to_string();
    let urls = api_urls(&entry, &tpl.self_api, action_api.as_str());

    let mut browser = Browser::open(&adapter::launch_options(&input))
        .map_err(|e| format!("无法启动浏览器: {e}"))?;
    // 读会话的每一步都可能失败。无论成败浏览器都要关：它带着用户的登录会话。
    let cookies = adapter::with_bound_session(&mut browser, &input, |flow, session| {
        flow.cookies(session, &urls)
            .map_err(|e| format!("读取站点登录会话失败: {e}"))
    });
    browser.close();
    let cookies = cookies?;

    let cookie = cookie_header(&cookies, &host_of(&entry), chrono::Utc::now().timestamp());
    if cookie.is_empty() {
        return Err("没有读到站点的登录会话，请先重新连接站点账号".into());
    }
    Ok(json!({
        "cookie": cookie,
        "user_id": user_id,
        "identity": conn.account_label,
        "done_field": status.done_field,
        "receipt_field": receipt_field,
        "checkin_path": action_api,
        "status_path": status.api,
        "self_path": tpl.self_api,
    }))
}

/// 把凭据交给云端。`payload` 按值传入：发完这次请求它就离开作用域，调用方手里不再有副本。
///
/// 成功时顺手更新云端状态里的两件事：这份凭据现在对应哪个账号（给任务卡看），
/// 以及「上次没传上去」那条提示可以撤了 —— 它只能由上传成功来解除。
pub(super) fn upload(
    client: &CloudClient,
    data_dir: &Path,
    key: &CredentialKey,
    label: String,
    origin: String,
    payload: Value,
) -> Result<(), String> {
    if key.kind == crate::daily::Site::AgentrouterClaim.credential()
        && !client.meta()?.agentrouter_claim
    {
        return Err("请升级云端服务后再切换 AgentRouter 自动领取".into());
    }
    if key.kind == crate::daily::Site::Minimax.credential() && !client.meta()?.minimax {
        return Err("请升级云端服务后再切换 MiniMax Code 自动签到".into());
    }
    if key.kind == crate::daily::Site::Modelscope.credential() && !client.meta()?.modelscope {
        return Err("请升级云端服务后再切换魔搭自动签到".into());
    }
    let meta = client.put_credential(json!({
        "kind": key.kind,
        "subject": key.subject,
        "label": label,
        "origin": origin,
        "payload": payload,
    }));
    // 明文只到这一步：请求已经发完，立刻丢掉
    drop(payload);
    // 服务器回的元数据只用来判断成没成，失败原因原样往上传。
    // 其中的指纹是对**明文**算的摘要，不记日志：日志文件是明文落盘的，
    // Zepp 密码这种强度不高的秘密不该多一个可被离线比对的入口
    meta?;
    let slug = key.slug();
    store::clear_cred_issue(data_dir, &slug);
    store::remember_cred(data_dir, &slug, &label);
    // 只记「哪一份」：用途与主体（授权引用或 default），不含任何凭据内容
    log::info!("已上传云端凭据（{slug}）");
    Ok(())
}

/// 改一个任务的「由云端执行」并落盘。成功后它随之进出本地的时间表。
pub(super) fn set_cloud(state: &AppState, task_id: &str, cloud: bool) -> Result<(), String> {
    set_location(state, task_id, cloud, false)
}

fn set_location(
    state: &AppState,
    task_id: &str,
    cloud: bool,
    activate: bool,
) -> Result<(), String> {
    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    if cloud && let Some(task) = cfg.tasks.iter().find(|t| t.id == task_id) {
        if let Some(reason) = cfg.cloud_blocker(task) {
            return Err(reason);
        }
        if !crate::checkin::acceptance::eligible(&cfg, task, false) {
            return Err("授权或验收已变更，请重新核对".into());
        }
    }
    let mut next = cfg.clone();
    let task = next
        .tasks
        .iter_mut()
        .find(|t| t.id == task_id)
        .ok_or("任务不存在")?;
    let old = next.handoffs.get(task_id);
    if old.is_some_and(|h| h.pending && (cloud || !h.cloud)) {
        return Err("执行位置等待同步".into());
    }
    if task.cloud == cloud {
        return Ok(());
    }
    // 开启云端执行时，把本地今天已手动执行过的事实折算成计划时点带进交接，
    // 免得同一个时点被云端再补跑一次；切回本机仍按自动标记交接。
    let last = if cloud {
        crate::marker::handoff_last(
            crate::marker::load(&state.data_dir).get(task_id),
            crate::marker::load_manual(&state.data_dir).get(task_id),
            &task.schedule,
            chrono::Local::now(),
        )
    } else {
        crate::marker::load(&state.data_dir).get(task_id)
    };
    // 两个方向在收到回执之前都不能在本机领取。
    task.cloud = true;
    // 云端新任务以暂停状态创建。启用和交接必须同一次落盘，不能留下本机运行窗口。
    if cloud && activate {
        task.enabled = true;
    }
    let handoff = config::Handoff {
        id: uuid::Uuid::new_v4().to_string(),
        version: chrono::Utc::now()
            .timestamp_millis()
            .max(old.map_or(1, |h| h.version + 1)),
        pending: true,
        cloud,
        last,
        claim_day: if cloud
            && matches!(
                task.spec,
                TaskSpec::DailyCheckin {
                    site: crate::daily::Site::AgentrouterClaim
                }
            ) {
            match std::fs::read_to_string(crate::commands::daily_marker(&state.data_dir, task_id)) {
                Ok(day) => Some(day),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(_) => return Err("无法读取领取登记".into()),
            }
        } else {
            None
        },
    };
    next.handoffs.insert(task_id.into(), handoff);
    config::save(&state.data_dir, &next).map_err(|e| e.to_string())?;
    *cfg = next;
    // guard 还在手上，直接读，不能再 lock 一次
    state.sched.update_tracks(crate::app_state::tracks_of(&cfg));
    Ok(())
}

/// 读出 `task` 所用授权的站点会话，连同上传时要带的展示信息。
///
/// 整个过程占着那个授权的会话锁（与绑定、签到执行互斥），浏览器关掉才放。
/// 返回 (标签, 站点入口, 明文凭据)。
pub(super) fn export_site(
    state: &AppState,
    cfg: &AppConfig,
    task: &TaskConfig,
) -> Result<(String, String, Value), String> {
    let (tpl, conn) = site_of(cfg, task)?;
    // 读会话要开这个授权的浏览器配置目录。等不到锁就明说，不硬闯 ——
    // 两个浏览器抢同一个配置目录，谁也说不清会话是谁的。
    let lock = state.profile_lock(&conn.id);
    let _lease = try_acquire(&lock, SESSION_LOCK_WAIT)
        .ok_or("站点会话正被占用（可能正在绑定账号或执行签到），请稍后再试")?;
    let payload = site_payload(&state.data_dir, cfg, task)?;
    Ok((
        conn.account_label.clone(),
        tpl.origin_for(&conn.origin).to_string(),
        payload,
    ))
}

/// 旧云端（快照协议 < 3 或迁移未完成）只认得一份 `default` 刷步凭据：
/// 只能有一条云端刷步任务，否则后上传的那份会覆盖前一条的账号密码。
pub(super) fn legacy_multi_zepp_blocker(
    cfg: &AppConfig,
    task: &TaskConfig,
    st: &CloudState,
) -> Option<String> {
    if !matches!(task.spec, TaskSpec::ZeppStep { .. }) || st.supports_zepp_accounts() {
        return None;
    }
    let another = cfg
        .tasks
        .iter()
        .any(|t| t.id != task.id && t.cloud && matches!(t.spec, TaskSpec::ZeppStep { .. }));
    if !another {
        return None;
    }
    Some(if st.server_snapshot_schema >= 3 {
        "云端刷步账号迁移还没有完成，暂时只能保留一条云端刷步任务，请稍后重试（可在设置页查看凭据问题）"
            .into()
    } else {
        "当前云端版本只能运行一个刷步账号，请先升级云端（或把其他刷步任务切回本机执行）".into()
    })
}

/// 旧云端（快照协议 < 4）不认识刷步扩展参数（固定/分段/递增、上限、补写、指定设备、
/// 最小间隔、每日浮动等）。配置了这些行为的任务不能悄悄降级成区间随机执行。
pub(super) fn legacy_step_modes_blocker(task: &TaskConfig, st: &CloudState) -> Option<String> {
    if st.supports_step_modes() {
        return None;
    }
    let TaskSpec::ZeppStep { step, .. } = &task.spec else {
        return None;
    };
    step.needs_schema4().then(|| {
        "任务用了新版步数设置（固定/分时段/递增等），当前云端版本不支持，请先升级云端服务".into()
    })
}

/// 开启某个任务的云端执行：检查前提 → 取凭据 → 上传 → 上传成功才改配置。
///
/// 任何一步失败都返回错误，配置原样不动。站点签到会开一次无头浏览器读会话，
/// 整个过程占着那个授权的会话锁（与绑定、签到执行互斥）。
pub fn enable(app: &AppHandle, task_id: &str, activate: bool) -> Result<(), String> {
    let state = app.state::<AppState>();
    let data_dir = state.data_dir.clone();
    if state.installing.load(Ordering::SeqCst) {
        return Err("正在安装更新，请重启后再试".into());
    }
    let st0 = store::load(&data_dir);
    if !st0.paired() {
        return Err("还没有连接云端".into());
    }
    let client = CloudClient::new(&st0.server_origin(), &st0.token)?;
    // 先刷新云端协议能力：服务器支持多账号时把旧凭据迁到账号主体，再决定新凭据存哪
    sync::refresh_capabilities(app, &data_dir, &client);
    let st = store::load(&data_dir);
    let cfg = state
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let Some(task) = cfg.tasks.iter().find(|t| t.id == task_id) else {
        return Err("任务不存在（可能已删除）".into());
    };
    if let Some(reason) = cfg.cloud_blocker(task) {
        return Err(reason);
    }
    if !crate::checkin::acceptance::eligible(&cfg, task, false) {
        return Err("请先在本机完成两个签到日和重启验证".into());
    }
    client.require_handoff()?;
    if matches!(task.spec, TaskSpec::ZeppStep { .. })
        && st.server_snapshot_schema >= 3
        && !st.zepp_accounts_migrated
    {
        return Err("云端刷步账号迁移还没有完成，请稍后重试（可在设置页查看凭据问题）".into());
    }
    if let Some(reason) = legacy_multi_zepp_blocker(&cfg, task, &st) {
        return Err(reason);
    }
    if let Some(reason) = legacy_step_modes_blocker(task, &st) {
        return Err(reason);
    }
    let _daily_guard = matches!(task.spec, TaskSpec::DailyCheckin { .. })
        .then(|| state.run_lock.lock().unwrap_or_else(|e| e.into_inner()));
    if task.cloud {
        return Err("已在云端或等待同步".into());
    }
    let key = CredentialKey::of(task, &st);

    let (label, origin, payload) = match &task.spec {
        TaskSpec::ZeppStep { .. } => {
            let payload = zepp_payload(&cfg, task)?;
            let label = config::mask_user(text(&payload, "username"));
            (label, String::new(), payload)
        }
        TaskSpec::SiteCheckin { .. } => export_site(&state, &cfg, task)?,
        TaskSpec::DailyCheckin { site } => {
            crate::commands::daily_payload(&state.data_dir, *site, task, &st.server_origin())?
        }
        TaskSpec::ManualCheckin { .. } => return Err("人工签到提醒只能在本地执行".into()),
    };
    upload(&client, &data_dir, &key, label, origin, payload)?;

    let run =
        _daily_guard.unwrap_or_else(|| state.run_lock.lock().unwrap_or_else(|e| e.into_inner()));
    if let Err(e) = set_location(&state, task_id, true, activate) {
        // 凭据传上去了，任务却没能标成云端执行（配置只读、任务刚被删掉）。
        // 但同一份凭据可能还被别的任务用着 —— 凭据是按授权存的，一个站点授权下
        // 可以有好几个签到任务。删掉它会让那些任务立刻变成「凭据已撤销」，
        // 所以只收确实没人用的那一份。
        let still_used = key.tasks_using(&cfg, &st).iter().any(|id| id != task_id);
        if still_used {
            log::warn!("凭据已上传，但任务没能改成云端执行：{e}；这份凭据还有别的任务在用，留着");
        } else {
            // 别在服务器上留一份没人认领的会话
            log::warn!("凭据已上传，但任务没能改成云端执行：{e}；收回刚上传的那份");
            let _ = client.delete_credential(key.kind, &key.subject);
            // 刚记下的「云端使用 xxx」也随之作废：服务器上没有这份了
            store::forget_cred(&data_dir, &key.slug());
        }
        return Err(e);
    }
    drop(run);
    refresh_tray_title(app);
    sync::push(app)
        .map(|_| ())
        .map_err(|e| format!("等待同步，稍后自动重试。{e}"))
}

pub(crate) fn require_handoff(state: &AppState) -> Result<(), String> {
    let st = store::load(&state.data_dir);
    if !st.paired() {
        return Err("还没有连接云端".into());
    }
    CloudClient::new(&st.server_origin(), &st.token)?.require_handoff()
}

/// 云端连接不可用时，只把指定任务切回本机；其它任务仍需保留自己的交接记录。
fn switch_to_local_offline(next: &mut config::AppConfig, task_id: &str) -> Result<(), String> {
    let task = next
        .tasks
        .iter_mut()
        .find(|task| task.id == task_id)
        .ok_or("任务不存在")?;
    if task.cloud {
        task.cloud = false;
        if next.handoffs.remove(task_id).is_some() {
            // 云端无法确认在途运行是否完成，先保持暂停，避免本机重复执行。
            task.enabled = false;
        }
    }
    Ok(())
}

pub fn disable(app: &AppHandle, task_id: &str) -> Result<(), String> {
    let state = app.state::<AppState>();
    let st = store::load(&state.data_dir);
    if !st.paired() {
        // Revoked or signed-out devices cannot request a server handoff.
        // Persist the local fallback so the task can resume after restart.
        let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = cfg.clone();
        let was_cloud = next
            .tasks
            .iter()
            .find(|task| task.id == task_id)
            .ok_or("任务不存在")?
            .cloud;
        switch_to_local_offline(&mut next, task_id)?;
        if was_cloud {
            config::save(&state.data_dir, &next)
                .map_err(|e| format!("保存本地执行位置失败：{e}"))?;
            state
                .sched
                .update_tracks(crate::app_state::tracks_of(&next));
            *cfg = next;
            drop(cfg);
            refresh_tray_title(app);
        }
        return Err("已在本机切回执行；云端连接不可用，无法核实最后一次交接结果，请先检查执行日志再启用任务。".into());
    }
    require_handoff(&state)?;
    // 先在本机把云端最新的那份凭据接回来，再改配置。
    //
    // 顺序不能反：一旦标成本机执行，调度随时可能触发一次，而那时本机手上还是
    // 上传时的旧令牌。上游续期会轮换令牌（星驰的 refresh_token 一用即作废），
    // 云端跑过的天数越多，本机这份越必然是废的 —— 直接切回来就是「授权莫名失效」。
    //
    // 接不回来**不拦切换**：用户可能就是想切回来重新授权，硬拦着等于把人锁在云端。
    // 但要把话讲清楚，别让他第二天早上才发现授权是坏的。
    let warning = restore_daily_from_cloud(&state, task_id).err();
    set_cloud(&state, task_id, false)?;
    sync::push(app)
        .map(|_| ())
        .map_err(|e| format!("等待同步，稍后自动重试。{e}"))?;
    match warning {
        Some(w) => Err(format!("已切回本机，但授权需要重新确认：{w}")),
        None => Ok(()),
    }
}

/// 把云端那份（可能已被续期轮换过的）后台签到凭据取回本机。
///
/// 只对后台签到任务生效：星驰/WorkBuddy 这类靠滚动令牌续命的站点，令牌是**一次性**
/// 的，云端用掉之后本机那份即失效。站点会话类（浏览器 Cookie）不在此列 —— 那份
/// 云端本来也不回读，且切回本机时浏览器会话仍在本地。
///
/// 返回 `Err` 表示「没能接回」，由调用方决定怎么提示（不阻断切换）。
fn restore_daily_from_cloud(state: &AppState, task_id: &str) -> Result<(), String> {
    let cfg = state
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let Some(task) = cfg.tasks.iter().find(|t| t.id == task_id) else {
        return Ok(());
    };
    let TaskSpec::DailyCheckin { site } = &task.spec else {
        return Ok(());
    };
    if !task.cloud {
        return Ok(());
    }
    let st = store::load(&state.data_dir);
    if !st.paired() {
        return Ok(());
    }
    // 云端没存过这份（比如刚建的任务还没上传），就没什么可接的
    let key = CredentialKey::of(task, &st);
    let client = CloudClient::new(&st.server_origin(), &st.token)?;
    let payload = match client.read_credential(key.kind, &key.subject) {
        Ok(v) => v,
        Err(e) => {
            // 404 是正常情况：云端确实没有这份凭据
            log::info!("切回本机时没取到云端凭据（{task_id}）：{e}");
            return Err(format!("云端没有可接回的授权（{e}）"));
        }
    };
    // 形状不对就不要往回写：宁可让执行时报「需要重新授权」，也不能把坏数据
    // 写进本机凭据，那样连原始内容都找不回来。
    if crate::commands::daily_payload_check(*site, &payload).is_err() {
        return Err("云端凭据格式不正确，请重新授权".into());
    }
    let packed = serde_json::to_string(&payload).map_err(|_| "云端凭据无法序列化")?;
    crate::commands::store_daily_token(&state.data_dir, task_id, &packed)?;
    log::info!("已把云端最新凭据接回本机（{task_id}）");
    Ok(())
}

pub(crate) fn revoke_unused(app: &AppHandle, key: &CredentialKey) -> Result<(), String> {
    let state = app.state::<AppState>();
    let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let st = store::load(&state.data_dir);
    if !key.tasks_using(&cfg, &st).is_empty() {
        return Ok(());
    }
    drop(cfg);
    revoke(app, key)
}

/// 删掉服务器上的一份凭据。失败时返回的只是失败本身，怎么办由调用方按场景补上。
///
/// 没连接云端时无从删起，只记一笔：本地早已不再由云端执行，那份要到云端网页手动删。
pub(super) fn revoke(app: &AppHandle, key: &CredentialKey) -> Result<(), String> {
    let state = app.state::<AppState>();
    let data_dir = state.data_dir.clone();
    let st = store::load(&data_dir);
    if !st.paired() {
        log::info!(
            "没有连接云端，服务器上的凭据（{} {}）需要到云端网页手动删除",
            key.kind,
            key.subject
        );
        return Ok(());
    }
    let client = CloudClient::new(&st.server_origin(), &st.token)?;
    client
        .delete_credential(key.kind, &key.subject)
        .map_err(|e| {
            let failure = format!("服务器上的凭据没有删掉：{e}");
            store::note_error(&data_dir, &failure);
            failure
        })?;
    // 服务器上没有了：任务卡不该再说「云端使用 xxx」
    store::forget_cred(&data_dir, &key.slug());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_switch_removes_only_the_selected_task_handoff() {
        let mut first = config::TaskConfig::default_zepp_step();
        first.id = "first".into();
        first.cloud = true;
        let mut second = config::TaskConfig::default_zepp_step();
        second.id = "second".into();
        second.cloud = true;
        let mut cfg = config::AppConfig {
            tasks: vec![first, second],
            ..Default::default()
        };
        for id in ["first", "second"] {
            cfg.handoffs.insert(
                id.into(),
                config::Handoff {
                    id: format!("handoff-{id}"),
                    version: 1,
                    pending: true,
                    cloud: true,
                    last: Default::default(),
                    claim_day: None,
                },
            );
        }

        switch_to_local_offline(&mut cfg, "first").unwrap();

        assert!(!cfg.tasks[0].cloud);
        assert!(!cfg.tasks[0].enabled);
        assert!(!cfg.handoffs.contains_key("first"));
        assert!(cfg.tasks[1].cloud);
        assert!(cfg.handoffs.contains_key("second"));
    }

    #[test]
    fn enabling_cloud_carries_todays_manual_run_into_handoff() {
        let dir =
            std::env::temp_dir().join(format!("timerbox_site_cloud_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut task = config::TaskConfig::default_zepp_step();
        task.schedule.times = vec!["00:00".into()];
        task.schedule.weekdays = vec![0, 1, 2, 3, 4, 5, 6];
        task.schedule.jitter_mins = 0;
        let mut cfg = config::AppConfig {
            accounts: vec![config::Account {
                id: "acc".into(),
                user: "u".into(),
                password: "p".into(),
                enabled: true,
            }],
            tasks: vec![task.clone()],
            ..Default::default()
        };
        if let TaskSpec::ZeppStep { account_id, .. } = &mut cfg.tasks[0].spec {
            *account_id = "acc".into();
        }
        let state = crate::app_state::AppState::new(dir.clone(), cfg);
        let now = chrono::Local::now();
        crate::marker::mark_manual(
            &dir,
            &task.id,
            &now.format("%F").to_string(),
            &now.format("%H:%M").to_string(),
        );

        set_cloud(&state, &task.id, true).unwrap();

        let cfg = config::load(&dir);
        let h = &cfg.handoffs[&task.id];
        assert!(h.pending && h.cloud);
        assert_eq!(h.last.date, now.format("%F").to_string());
        assert_eq!(h.last.slot, "00:00", "手动时刻应折算到当天已过的计划时点");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
