use super::*;

/// 那唯一一个启用的 Zepp 账号。不是恰好一个时报 [`AppConfig::cloud_blocker`] 的原因。
pub(super) fn zepp_account<'a>(
    cfg: &'a AppConfig,
    task: &TaskConfig,
) -> Result<&'a Account, String> {
    let enabled: Vec<&Account> = cfg.accounts.iter().filter(|a| a.enabled).collect();
    match enabled.as_slice() {
        [one] => Ok(one),
        _ => Err(cfg
            .cloud_blocker(task)
            .unwrap_or_else(|| "云端刷步目前只支持单个启用的账号".into())),
    }
}

/// 刷步任务的凭据：那唯一一个启用的账号，加上这个任务的步数区间与是否回读。
///
/// 云端拿着这一份照着做：登录、按区间随机、回读。所以区间或回读开关在本地改了，
/// 要重新上传一次（见 [`refresh_zepp`]）。
pub fn zepp_payload(cfg: &AppConfig, task: &TaskConfig) -> Result<Value, String> {
    let TaskSpec::ZeppStep {
        min_step,
        max_step,
        verify,
    } = task.spec
    else {
        return Err("这不是刷步任务".into());
    };
    let account = zepp_account(cfg, task)?;
    if account.user.trim().is_empty() || account.password.is_empty() {
        return Err("Zepp 账号或密码是空的，先补上再开启云端执行".into());
    }
    Ok(json!({
        "username": account.user.trim(),
        "password": account.password,
        "min_step": min_step,
        "max_step": max_step,
        "verify": verify,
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
        let key = CredentialKey::of(task);
        let failed = |what: String| {
            log::warn!("云端刷步的参数没有更新: {what}");
            store::note_cred_issue(&data_dir, &key.slug(), &what);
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
