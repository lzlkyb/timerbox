use super::*;
use tauri::Emitter;

/// 刷步任务绑定的账号：存在、启用、有密码。不满足时给出 [`AppConfig::cloud_blocker`] 的原因。
pub(super) fn zepp_account<'a>(
    cfg: &'a AppConfig,
    task: &TaskConfig,
) -> Result<&'a Account, String> {
    let TaskSpec::ZeppStep { account_id, .. } = &task.spec else {
        return Err("这不是刷步任务".into());
    };
    cfg.zepp_account_of(account_id)
        .map_err(|reason| cfg.cloud_blocker(task).unwrap_or(reason))
}

/// 刷步任务的凭据：绑定的那个账号，加上这个任务的全部步数设置（模式、区间、折算、
/// 上限、回读、设备、节奏）。云端拿着这一份照着做：登录、算目标、写、回读。
///
/// 旧字段 `min_step/max_step/verify/auto_bind` 保留原名放在顶层，旧云端只认这四项也不会坏；
/// 新字段由新云端解析，缺省即旧行为。
pub fn zepp_payload(cfg: &AppConfig, task: &TaskConfig) -> Result<Value, String> {
    let TaskSpec::ZeppStep {
        account_id: _,
        step,
    } = &task.spec
    else {
        return Err("这不是刷步任务".into());
    };
    let account = zepp_account(cfg, task)?;
    if account.user.trim().is_empty() || account.password.is_empty() {
        return Err("Zepp 账号或密码是空的，先补上再开启云端执行".into());
    }
    // 注意：stagger_mins 不进 payload（它只影响桌面端批量建任务时的时间表）
    Ok(json!({
        "username": account.user.trim(),
        "password": account.password,
        "min_step": step.min_step,
        "max_step": step.max_step,
        "verify": step.verify,
        "auto_bind": step.auto_bind,
        "step_mode": step.step_mode,
        "fixed_step": step.fixed_step,
        "segments": step.segments,
        "ramp_floor_pct": step.ramp_floor_pct,
        "ramp_end": step.ramp_end,
        "daily_cap": step.daily_cap,
        "inc_min": step.inc_min,
        "inc_max": step.inc_max,
        "keep_higher": step.keep_higher,
        "readback_retries": step.readback_retries,
        "readback_interval_secs": step.readback_interval_secs,
        "repost_on_mismatch": step.repost_on_mismatch,
        "device_id": step.device_id,
        "min_gap_mins": step.min_gap_mins,
        "daily_swing_pct": step.daily_swing_pct,
        "daily_goal": step.daily_goal,
    }))
}

/// 刷步任务的步数区间、回读开关或账号密码在本地改了：把新的那份重新传给云端。
///
/// 云端拿着的是最近一次上传的那份。放到后台线程，不占界面线程。传失败时记在
/// **凭据问题**上（不是 `last_error`）：云端会继续用旧的那份执行，而这条提示
/// 必须留到用户看到、并重新上传成功为止 —— 被下一次同步顺手清掉就等于没说。
pub fn refresh_zepp(app: AppHandle, task_id: String) {
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let data_dir = state.data_dir.clone();
        let st = store::load(&data_dir);
        if !st.paired() {
            return;
        }
        let cfg = state
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(task) = cfg.tasks.iter().find(|t| t.id == task_id && t.cloud) else {
            return;
        };
        let key = CredentialKey::of(task, &st);
        let failed = |what: String| {
            log::warn!("云端刷步的参数没有更新: {what}");
            store::note_cred_issue(&data_dir, &key.slug(), &what);
            let _ = app.emit("cloud-runs", ());
        };
        let payload = match zepp_payload(&cfg, task) {
            Ok(p) => p,
            Err(e) => return failed(e),
        };
        let Ok(client) = CloudClient::new(&st.server_origin(), &st.token) else {
            return failed("连不上云端，账号信息没有更新".into());
        };
        let label = config::mask_user(text(&payload, "username"));
        if let Err(e) = upload(&client, &data_dir, &key, label, String::new(), payload) {
            failed(e);
        }
    });
}

/// 旧云端升级到支持多账号（快照协议 ≥ 3）后的一次性迁移：
/// 把每个云端刷步任务的凭据改存到 `zepp-account:<account_id>`，推一份带账号绑定的快照，
/// 成功后本地切到账号主体并删掉旧的 `zepp-account:default`。
///
/// 必须在 `PUSH_LOCK` 内调用，避免与普通快照推送互相覆盖。
pub(crate) fn migrate_zepp_accounts(app: &AppHandle, client: &CloudClient) -> Result<(), String> {
    let state = app.state::<AppState>();
    let data_dir = state.data_dir.clone();
    let cfg = state
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    // 先上传所有账号主体凭据：失败就退回旧的 default 路径，云端任务照常跑
    for task in cfg
        .tasks
        .iter()
        .filter(|t| t.cloud && matches!(t.spec, TaskSpec::ZeppStep { .. }))
    {
        let TaskSpec::ZeppStep { account_id, .. } = &task.spec else {
            continue;
        };
        let id = account_id.trim();
        if id.is_empty() {
            return Err(format!("任务「{}」还没有绑定账号", task.name));
        }
        let key = CredentialKey {
            kind: KIND_ZEPP,
            subject: id.to_string(),
        };
        let payload = zepp_payload(&cfg, task)?;
        let label = config::mask_user(text(&payload, "username"));
        upload(client, &data_dir, &key, label, String::new(), payload)?;
    }
    // 凭据已就位，推一份带账号绑定的快照。这一步成功后云端才开始按账号主体找凭据。
    let st = store::load(&data_dir);
    let snapshot = sync::snapshot_with_capability(&cfg, st.cloud_tasks_only, true);
    sync::send_snapshot_now(app, client, &snapshot)?;
    // 从这里起本地也按账号主体找凭据；旧的 default 清理失败只留标记，下次同步再试
    let mut st = store::load(&data_dir);
    st.zepp_accounts_migrated = true;
    st.zepp_default_pending_cleanup = true;
    store::save(&data_dir, &st).map_err(|e| format!("保存云端迁移状态失败: {e}"))?;
    cleanup_zepp_default(client, &data_dir);
    Ok(())
}

/// 清理迁移前留在云端的那份默认刷步凭据。失败只保留待清理标记，下次同步再试。
pub(crate) fn cleanup_zepp_default(client: &CloudClient, data_dir: &Path) {
    match client.delete_credential(KIND_ZEPP, ZEPP_SUBJECT) {
        Ok(()) => {
            let mut st = store::load(data_dir);
            if st.zepp_default_pending_cleanup {
                st.zepp_default_pending_cleanup = false;
                if let Err(e) = store::save(data_dir, &st) {
                    log::warn!("保存默认凭据清理状态失败: {e}");
                }
            }
            store::forget_cred(data_dir, &format!("{KIND_ZEPP}:{ZEPP_SUBJECT}"));
        }
        Err(e) => log::warn!("旧的默认刷步凭据没有删掉，下次同步再试: {e}"),
    }
}
