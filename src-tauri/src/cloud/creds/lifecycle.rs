use super::*;
use tauri::Emitter;

/// 断开前也必须拿到云端停跑回执，否则保留令牌供重试。
pub fn before_unpair(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<AppState>();
    let cfg = state
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if cfg.tasks.iter().any(|t| t.cloud) {
        require_handoff(&state)?;
        if cfg.handoffs.values().any(|h| h.pending) {
            return Err("执行位置等待同步，请稍后再断开".into());
        }
        for task in cfg.tasks.iter().filter(|t| t.cloud) {
            set_cloud(&state, &task.id, false)?;
        }
        sync::push(app)?;
    }
    let mut current = state.config.lock().unwrap_or_else(|e| e.into_inner());
    if current.tasks.iter().any(|t| t.cloud) {
        return Err("执行位置等待同步".into());
    }
    let mut next = current.clone();
    let st = store::load(&state.data_dir);
    take_back(&mut next, &st);
    config::save(&state.data_dir, &next).map_err(|e| e.to_string())?;
    *current = next;
    Ok(())
}

/// 收尾的前半段，断开与「云端不再认这台电脑」共用：由云端执行的任务全部改回本地执行，
/// 时间表与托盘跟着变，配置落盘。返回 (它们用到的凭据地址，改了几个任务，落盘失败的原因)；
/// 没有任务由云端执行时都是空的。
///
/// 落盘失败也不往回滚：内存里的配置已经改回本地，时间表也跟着变了。原因交回给调用方，
/// 由它按场景告诉用户怎么办。
pub(super) fn take_cloud_tasks_back(
    app: &AppHandle,
) -> (Vec<CredentialKey>, usize, Option<String>) {
    let state = app.state::<AppState>();
    let st = store::load(&state.data_dir);
    let (keys, flipped, unsaved) = {
        // 拿一次 guard，原地改，改完存；改完绝不回头再 lock 一次
        let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        let had_handoffs = !cfg.handoffs.is_empty();
        let (keys, flipped) = take_back(&mut cfg, &st);
        if !had_handoffs && flipped == 0 {
            return (keys, 0, None);
        }
        // 内存里的配置已经改回本地，时间表跟着它走
        state.sched.update_tracks(crate::app_state::tracks_of(&cfg));
        let unsaved = config::save(&state.data_dir, &cfg)
            .err()
            .map(|e| e.to_string());
        (keys, flipped, unsaved)
    };
    refresh_tray_title(app);
    (keys, flipped, unsaved)
}

/// 云端已经不认这台电脑的令牌：设备在网页上被吊销，或云端账号被停用、被注销。
///
/// 云端那边不再跑这台设备的任务了；这里要是还把它们标着「由云端执行」，就成了
/// 云端不跑、本机也不跑。所以把任务全部改回本地执行。
///
/// 服务器上的凭据这台电脑已经删不着：云端吊销设备时会一并清掉；版本旧的服务器会留着，
/// 只能到网页上手动撤。
///
/// 返回 (改了几个任务, 配置落盘失败的原因)。落盘失败时内存里也已经改回本地。
pub fn after_revoked(app: &AppHandle) -> (usize, Option<String>) {
    let (_, flipped, unsaved) = take_cloud_tasks_back(app);
    (flipped, unsaved)
}

/// [`before_unpair`] 的配置部分：由云端执行的任务改回本地，收齐它们用到的凭据地址
/// （同一份凭据只收一次）。返回 (凭据地址，改了几个任务)；没有任务是云端执行时都是空的。
pub(super) fn take_back(cfg: &mut AppConfig, st: &CloudState) -> (Vec<CredentialKey>, usize) {
    let mut keys: Vec<CredentialKey> = Vec::new();
    let mut flipped = 0;
    for t in cfg.tasks.iter_mut().filter(|t| t.cloud) {
        let key = CredentialKey::of(t, st);
        if !keys.contains(&key) {
            keys.push(key);
        }
        // 被吊销后没有通道取回在途结果，禁止自动补跑。
        if cfg.handoffs.remove(&t.id).is_some() {
            t.enabled = false;
        }
        t.cloud = false;
        flipped += 1;
    }
    cfg.handoffs.clear();
    (keys, flipped)
}

/// 一条站点授权被解除：用它由云端执行的任务全部改回本地执行，云端那份会话随之删除。
///
/// 解除授权的意思是「会话消失」。任务开着云端执行时，云端手上还有一份同一个会话 ——
/// 不一起收走，就成了「授权解除了，云端却还在替这个账号签到」。
pub fn connection_removed(app: &AppHandle, connection: &str) -> Result<(), String> {
    let state = app.state::<AppState>();
    let cfg = state
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let ids: Vec<_> = cfg
        .tasks
        .iter()
        .filter(|t| {
            t.cloud
                && matches!(&t.spec, TaskSpec::SiteCheckin { connection: c, .. } if c == connection)
        })
        .map(|t| t.id.clone())
        .collect();
    if ids.is_empty() {
        let _ = revoke(
            app,
            &CredentialKey {
                kind: KIND_SITE,
                subject: connection.into(),
            },
        );
    } else {
        for id in ids {
            if !cfg.handoffs.get(&id).is_some_and(|h| h.pending && !h.cloud) {
                set_cloud(&state, &id, false)?;
            }
        }
        sync::push(app)?;
    }
    let mut current = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let mut next = current.clone();
    for task in &next.tasks {
        if !task.cloud
            && matches!(&task.spec, TaskSpec::SiteCheckin {connection:c,..} if c == connection)
        {
            next.handoffs.remove(&task.id);
        }
    }
    if next.handoffs != current.handoffs {
        config::save(&state.data_dir, &next).map_err(|e| e.to_string())?;
        *current = next;
    }
    Ok(())
}

/// 一次绑定（或重新授权）成功之后调用：这个授权下有任务由云端执行时，把**新的**会话
/// 交给云端。重新授权多半正是因为旧会话失效了 —— 云端手里那份同样是失效的，不换掉
/// 它会一直报「需要重新授权」。
///
/// `replaced` 是这次被顶掉的旧授权（同一个账号重新登录成功时，旧连接让位）：
/// 它们的凭据已无人引用，一并收走。放到后台线程，不拖慢绑定收尾。
pub fn after_bind(app: AppHandle, connection: String, replaced: Vec<String>) {
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        for old in &replaced {
            let key = CredentialKey {
                kind: KIND_SITE,
                subject: old.clone(),
            };
            if let Err(e) = revoke(&app, &key) {
                log::warn!("被顶掉的旧授权 {old} 的云端凭据没有收回: {e}");
            }
        }
        if !store::load(&state.data_dir).paired() {
            return;
        }
        let current = CredentialKey {
            kind: KIND_SITE,
            subject: connection,
        };
        let cfg = state
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let st = store::load(&state.data_dir);
        let Some(task) = cfg
            .tasks
            .iter()
            .find(|t| t.cloud && CredentialKey::of(t, &st) == current)
        else {
            return;
        };
        let uploaded = export_site(&state, &cfg, task).and_then(|(label, origin, payload)| {
            let st = store::load(&state.data_dir);
            let client = CloudClient::new(&st.server_origin(), &st.token)?;
            upload(&client, &state.data_dir, &current, label, origin, payload)
        });
        if let Err(e) = uploaded {
            // 云端手里还是旧的那份。绑定本身是成功的，不该因此报错；
            // 但这条提示要留到重新上传成功为止 —— 记在凭据问题上，别混进同步错误
            log::warn!("绑定成功，但云端执行的登录会话没有更新: {e}");
            store::note_cred_issue(&state.data_dir, &current.slug(), &e);
            let _ = app.emit("cloud-runs", ());
        }
    });
}

/// 重新上传「由云端执行」用到的那几份凭据：上次没传上去时用户点「重新上传」走的这条路。
///
/// 同一份凭据只传一次（一个授权下可以有好几个任务）；能传的都传，把失败的攒起来
/// 一起报 —— 一个账号出错不该挡住其余的。站点会话要开一次无头浏览器，所以这是个
/// 阻塞函数：调用方要放在阻塞线程池里。
pub fn reupload_all(app: &AppHandle) -> Result<usize, String> {
    let state = app.state::<AppState>();
    let data_dir = state.data_dir.clone();
    let st = store::load(&data_dir);
    if !st.paired() {
        return Err("还没有连接云端".into());
    }
    let client = CloudClient::new(&st.server_origin(), &st.token)?;
    let cfg = state
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let mut done = 0;
    let mut problems: Vec<String> = Vec::new();
    let mut seen: Vec<CredentialKey> = Vec::new();
    for task in cfg.tasks.iter().filter(|t| t.cloud) {
        let key = CredentialKey::of(task, &st);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key.clone());
        let built = match &task.spec {
            TaskSpec::ZeppStep { .. } => zepp_payload(&cfg, task).map(|payload| {
                let label = config::mask_user(text(&payload, "username"));
                (label, String::new(), payload)
            }),
            TaskSpec::SiteCheckin { .. } => export_site(&state, &cfg, task),
            TaskSpec::DailyCheckin { site } => {
                crate::commands::daily_payload(&state.data_dir, *site, task, &st.server_origin())
            }
            TaskSpec::ManualCheckin { .. } => continue,
        };
        let sent = built.and_then(|(label, origin, payload)| {
            upload(&client, &data_dir, &key, label, origin, payload)
        });
        match sent {
            Ok(()) => done += 1,
            Err(e) => {
                store::note_cred_issue(&data_dir, &key.slug(), &e);
                problems.push(format!("「{}」：{e}", task.name));
            }
        }
    }
    match problems.is_empty() {
        true => Ok(done),
        false => Err(problems.join("；")),
    }
}

/// 一个由云端执行的任务被删除：服务器上那份凭据没有别的任务在用了，就删掉。
///
/// 放到后台线程：要联网，不能占着界面线程。失败只记状态，删除任务本身已经完成。
pub fn forget_if_unused(app: AppHandle, key: CredentialKey) {
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let st = store::load(&state.data_dir);
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        if !key.tasks_using(&cfg, &st).is_empty() {
            return;
        }
        drop(cfg);
        // 快照先到：云端先忘掉这个任务，凭据再删
        let _ = sync::push(&app);
        if let Err(e) = revoke(&app, &key) {
            log::warn!("任务已删除，但没有收回去：{e}，需要到云端网页手动删除");
        }
    });
}
