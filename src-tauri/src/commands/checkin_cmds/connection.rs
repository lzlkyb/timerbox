use super::*;

/// 把绑定结果写成授权记录。读的是**此刻**的配置。
///
/// 绑定等了用户最多十分钟，这期间配置可能已经被改过（改任务、加账号、暂停别的
/// 任务……）。所以这里重新读、原地改，不拿调用方手上的任何快照 —— 用旧快照整体
/// 写回，会把这期间的所有改动一并抹掉。
///
/// 重新授权：恢复因这个授权被暂停的任务（「授权后继续定时执行」）。
/// 首次绑定：同一个站点账号如果已经绑过，旧连接让位，引用它的任务改指向新连接。
///
/// 哪些任务会被打开是有讲究的：**只恢复被应用暂停的**。用户自己关掉的任务，
/// 绑定账号不等于同意它定时执行，开关保持原样。
///
/// `create_task`：与授权记录同一次落盘地新建一个引用它的签到任务，返回新任务的 id。
pub(super) fn save_connection(
    state: &AppState,
    job: &BindJob,
    ok: &BindSuccess,
    conn_id: &str,
) -> Result<(crate::config::SiteConnection, Option<String>), String> {
    let (tpl, reauth, task, create_task) = (
        &job.tpl,
        job.reauth.is_some(),
        job.task.as_deref(),
        job.create_task,
    );
    // 授权和计划落盘后再发布给调度器，写入失败时旧授权仍可用。
    let mut current = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = current.clone();
    let mut stale = Vec::new();
    // 浏览器登录期间提醒可能被删除。只升级用户明确选中的同站提醒，保留原计划。
    let mut upgrade = None;
    if tpl.local_trial() {
        if let Some(id) = task {
            let current = cfg
                .tasks
                .iter()
                .find(|t| t.id == id && !t.cloud)
                .ok_or("原任务已变更")?;
            match &current.spec {
                TaskSpec::ManualCheckin { site, .. }
                    if !reauth && tpl.reminder_id() == Some(site.as_str()) =>
                {
                    upgrade = Some(id)
                }
                TaskSpec::SiteCheckin { template, .. } if *template == tpl.id => {}
                _ => return Err("原任务已变更，请重新选择".into()),
            }
        }
        if (create_task || upgrade.is_some())
            && cfg.site_connections.iter().any(|c| {
                c.template == tpl.id
                    && c.account_id == ok.account_id
                    && cfg
                        .tasks
                        .iter()
                        .any(|t| t.spec.checkin_ref().is_some_and(|(_, id)| id == c.id))
            })
        {
            return Err("该账号已有任务，请在原任务中操作".into());
        }
    }
    // 这个任务是不是「因为授权问题被应用暂停」的。必须在下面改动授权列表之前判断
    let task_was_auto_paused = task.is_some_and(|id| {
        cfg.site_connections
            .iter()
            .any(|c| c.paused_tasks.iter().any(|paused| paused == id))
    });
    let existing = cfg
        .site_connections
        .iter()
        .find(|c| c.id == conn_id)
        .cloned();
    let paused_tasks = if reauth {
        existing
            .as_ref()
            .map(|c| c.paused_tasks.clone())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let mut conn = crate::config::SiteConnection {
        id: conn_id.to_string(),
        template: tpl.id.clone(),
        origin: job.origin.clone(),
        login_method: ok.login_method.clone(),
        account_id: ok.account_id.clone(),
        account_label: ok.account_label.clone(),
        auth_state: AUTH_OK.into(),
        user_agent: ok.user_agent.clone(),
        ua_ch: ok.ua_ch.clone(),
        bound_at: chrono::Local::now().timestamp(),
        paused_tasks: Vec::new(),
        verification: existing.map(|old| old.verification).unwrap_or_default(),
    };
    crate::checkin::acceptance::invalidate_if_changed(&mut conn, tpl);
    if tpl.action.status_query().is_none() && ok.receipt.is_success() {
        crate::checkin::acceptance::record(
            &mut conn,
            tpl,
            &chrono::Local::now().date_naive().to_string(),
        );
    }

    if reauth {
        match cfg.site_connections.iter_mut().find(|c| c.id == conn_id) {
            Some(slot) => *slot = conn.clone(),
            None => cfg.site_connections.push(conn.clone()),
        }
        for id in &paused_tasks {
            if let Some(t) = cfg.tasks.iter_mut().find(|t| t.id == *id) {
                t.enabled = true;
            }
        }
        log::info!(
            "重新授权完成，恢复 {} 个被暂停的签到任务",
            paused_tasks.len()
        );
    } else {
        stale = cfg
            .site_connections
            .iter()
            .filter(|c| c.template == tpl.id && c.account_id == ok.account_id && c.id != conn_id)
            .cloned()
            .collect();
        for old in &stale {
            for t in cfg.tasks.iter_mut() {
                if t.spec.checkin_ref().is_some_and(|(_, c)| c == old.id)
                    && let TaskSpec::SiteCheckin { connection, .. } = &mut t.spec
                {
                    *connection = conn_id.to_string();
                }
                // 同一个账号重新登录成功，就是授权恢复了：旧连接上因授权问题
                // 暂停的任务同样该回来，不能因为换了连接 id 就一直停着
                if old.paused_tasks.iter().any(|id| id == &t.id) {
                    t.enabled = true;
                }
            }
        }
        cfg.site_connections
            .retain(|c| !stale.iter().any(|old| old.id == c.id));
        cfg.site_connections.push(conn.clone());
    }

    if let Some(id) = upgrade
        && let Some(t) = cfg.tasks.iter_mut().find(|t| t.id == id)
    {
        t.spec = TaskSpec::SiteCheckin {
            template: tpl.id.clone(),
            connection: conn_id.into(),
        };
        t.name = format!("{} · {}", tpl.label, conn.account_label);
    }

    // 从任务的「绑定账号 / 重新授权」入口进来：任务指向这次授权，
    // 并且只在「它是被应用暂停的」时恢复启用。判断要在上面改授权列表**之前**做：
    // 重新绑定同一账号时，记着暂停清单的旧连接已经被移走了。
    if let Some(task_id) = task
        && let Some(t) = cfg.tasks.iter_mut().find(|t| t.id == task_id)
        && let TaskSpec::SiteCheckin { connection, .. } = &mut t.spec
    {
        *connection = conn_id.to_string();
        if task_was_auto_paused {
            t.enabled = true;
        }
    }

    // 任务和授权记录写在同一份配置里：要么都在，要么都不在
    let created = create_task.then(|| {
        let id = super::super::task_cmds::new_task_id(crate::config::SITE_CHECKIN_ID);
        let mut task = config::TaskConfig {
            id: id.clone(),
            name: if tpl.local_trial() {
                format!("{} · {}", tpl.label, conn.account_label)
            } else {
                format!("{} 签到", tpl.label)
            },
            enabled: true,
            cloud: false,
            schedule: config::Schedule::default_checkin(),
            spec: TaskSpec::SiteCheckin {
                template: tpl.id.clone(),
                connection: conn_id.to_string(),
            },
        };
        if let Some(plan) = &job.plan {
            plan.apply(&mut task);
        }
        cfg.tasks.push(task);
        id
    });

    config::sanitize(&mut cfg)?;
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    *current = cfg;
    state
        .sched
        .update_tracks(crate::app_state::tracks_of(&current));
    drop(current);
    for old in &stale {
        if let Err(e) = browser::remove_profile(&state.data_dir, &old.id) {
            log::warn!(
                "旧授权 {} 的浏览器配置目录没有删掉，会话可能还在磁盘上: {e}",
                old.id
            );
        }
    }
    Ok((conn, created))
}

#[tauri::command]
pub fn cancel_site_bind(state: State<AppState>) {
    state.bind_cancel.store(true, Ordering::SeqCst);
}

pub(super) fn unbind_core(app: &AppHandle, connection: &str) -> Result<(), String> {
    let state = app.state::<AppState>();
    // 先确认可以交接，再移除本地授权。
    let needs_handoff = state
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .tasks
        .iter()
        .any(|t| {
            t.cloud
                && matches!(&t.spec, TaskSpec::SiteCheckin { connection: c, .. } if c == connection)
        });
    if needs_handoff {
        crate::cloud::creds::require_handoff(&state)?;
    }
    let lock = state.profile_lock(connection);
    // 先确认没有浏览器正在用这个配置目录
    let _lease =
        try_acquire(&lock, Duration::from_secs(10)).ok_or("该站点会话正在使用中，请稍后再试")?;
    // 浏览器数据删不干净时会话其实还留在磁盘上。授权记录照样删掉，但必须让用户
    // 知道并告诉他目录在哪 —— 只写一行日志等于骗他「会话已清除」。
    let profile = detach_connection(&state, connection)
        .and_then(|()| {
            browser::remove_profile(&state.data_dir, connection).map_err(|e| e.to_string())
        })
        .map_err(|e| {
            format!(
                "授权已解除，但浏览器数据没有删干净，请手动删除这个目录：{}（{e}）",
                browser::profile_dir(&state.data_dir, connection).display()
            )
        });
    // 浏览器数据已经处理完，会话锁可以放了：下面要联网，别让别的操作干等
    drop(_lease);
    // 这个会话在云端可能还有一份（任务开着「由云端执行」时上传的）。解除授权的意思
    // 是会话消失：相关的任务改回本地执行，云端那份一并收走。
    let cloud = crate::cloud::creds::connection_removed(app, connection);
    profile?;
    cloud
}

/// 解绑的配置部分：删掉授权记录。任务的开关**不动**。
///
/// 解绑之后这些任务跑不了，但也轮不到应用替用户做主：它们不进调度
/// （见 `app_state::is_schedulable`），重新绑定后需重新验收。
pub(super) fn detach_connection(state: &AppState, connection: &str) -> Result<(), String> {
    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    cfg.site_connections.retain(|c| c.id != connection);
    config::sanitize(&mut cfg)?;
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    // guard 还在手上，直接读，不能再 lock 一次
    state.sched.update_tracks(crate::app_state::tracks_of(&cfg));
    Ok(())
}
