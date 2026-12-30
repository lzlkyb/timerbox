//! 云端连接的界面命令：读状态、改地址、测试、配对、断开、立即同步。

use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use crate::app_state::AppState;
use crate::cloud::client::{CloudClient, CloudTrigger, Meta};
use crate::cloud::creds;
use crate::cloud::store::{self, CloudState};
use crate::cloud::sync;
use crate::config::{self, AppConfig, TaskSpec};

#[derive(Serialize)]
pub struct CloudView {
    /// 用户自定义地址；空串表示用默认
    pub origin: String,
    /// 编译进二进制的官方地址
    pub default_origin: String,
    /// 当前生效的地址是明文 http（非回环）：凭据会在网络上裸传。
    ///
    /// 界面必须把它显示出来，不能只留一条控制台日志——用户填完 `http://公网IP`
    /// 之后没有任何反馈，是安全也同时是交互问题。
    pub insecure: bool,
    /// 官方地址是不是还没配（编译时没设 `TIMERBOX_CLOUD_ORIGIN`）。
    ///
    /// 界面据此提示「请填自己的服务器」，而不是让用户对着一个示例域名点
    /// 「测试连接」然后收到 DNS 报错 —— 那种错误看起来像产品坏了。
    pub default_is_placeholder: bool,
    pub paired: bool,
    pub logged_in: bool,
    pub account_email: String,
    pub account_is_admin: bool,
    pub email: String,
    pub device_name: String,
    pub device_id: i64,
    pub last_sync: i64,
    pub last_error: String,
    /// 云端不再认这台电脑之后留下的说明；重新配对时清掉
    pub revoked_notice: String,
    /// 凭据上传失败的原因。与 `last_error` 分开：同步成功不会清它，只有
    /// 「这份凭据重新上传成功」或用户点「重新上传」才消失 —— 否则「密码改了
    /// 没传上去」会被下一次快照推送顺手抹掉，那正是用户回头查时要看的一条。
    pub cred_error: String,
    /// 「由云端执行」的任务各自在云端那边拿着谁的账号
    pub creds: Vec<CloudCred>,
    /// 本次注册操作附带的注册赠礼信息（方案 §3.8）：只有刚注册成功的那一次响应带，
    /// 之后重新读取云端状态时为 None（赠礼来源与到期日以会员状态里的 register_gift 为准）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub register_gift: Option<serde_json::Value>,
}

/// 云端手里一份凭据的「是谁」：任务卡据此显示「云端使用 138****0000」。
#[derive(Serialize)]
pub struct CloudCred {
    pub task_id: String,
    /// 云端存着的那份凭据对应的账号（已掩码）；没传过是空的
    pub label: String,
    /// 本地现在该用的账号。与 `label` 不一致，说明本地换过账号而云端那份还是旧的
    pub current: String,
}

pub(crate) fn view(st: &CloudState, cfg: &AppConfig) -> CloudView {
    CloudView {
        origin: st.origin.clone(),
        default_origin: store::DEFAULT_ORIGIN.to_string(),
        insecure: origin_insecure(st),
        default_is_placeholder: store::is_placeholder(store::DEFAULT_ORIGIN),
        paired: st.paired(),
        logged_in: !st.account_token.is_empty(),
        account_email: st.account_email.clone(),
        account_is_admin: st.account_is_admin,
        email: st.email.clone(),
        device_name: st.device_name.clone(),
        device_id: st.device_id,
        last_sync: st.last_sync,
        last_error: st.last_error.clone(),
        revoked_notice: st.revoked_notice.clone(),
        cred_error: st
            .cred_issues
            .values()
            .cloned()
            .collect::<Vec<_>>()
            .join("；"),
        creds: creds_view(cfg, st),
        register_gift: None,
    }
}

/// 读一份配置快照给面板用：只读，锁一下就走。
pub(super) fn cfg_of(state: &AppState) -> AppConfig {
    state
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// 每个「由云端执行」的任务在云端那边拿着谁的账号。
///
/// 两个都只是掩码，不含凭据本身。站点任务按授权找，所以同一个授权下的几个任务
/// 显示的是同一个账号；刷步按「唯一启用的账号」算，多账号时 `current` 留空 ——
/// 那时 `cloud_blocker` 已经在任务卡上说明为什么不能上云了。
fn creds_view(cfg: &AppConfig, st: &CloudState) -> Vec<CloudCred> {
    cfg.tasks
        .iter()
        .filter(|t| t.cloud)
        .filter_map(|t| {
            let key = creds::CredentialKey::of(t, st);
            let current = match &t.spec {
                TaskSpec::DailyCheckin { .. } => t.name.clone(),
                TaskSpec::ManualCheckin { .. } => return None,
                TaskSpec::ZeppStep { account_id, .. } => cfg
                    .accounts
                    .iter()
                    .find(|a| a.id == *account_id)
                    .map(|a| config::mask_user(&a.user))
                    .unwrap_or_default(),
                TaskSpec::SiteCheckin { connection, .. } => cfg
                    .site_connections
                    .iter()
                    .find(|c| c.id == *connection)
                    .map(|c| c.account_label.clone())
                    .unwrap_or_default(),
            };
            Some(CloudCred {
                task_id: t.id.clone(),
                label: st.cred_labels.get(&key.slug()).cloned().unwrap_or_default(),
                current,
            })
        })
        .collect()
}

/// 解析当前生效的云端地址；明文 http 时统一打一条警告。
///
/// 所有连接入口（登录、配对、测试、同步）都经过这里，所以日志覆盖是齐的。
fn effective_origin(origin: &str) -> Result<String, String> {
    let parsed = store::normalize_origin_loose(origin)?;
    if parsed.insecure {
        log::warn!(
            "云端地址是明文 http（{}）：令牌会在网络上裸传，仅用于内测",
            parsed.origin
        );
    }
    Ok(if parsed.origin.is_empty() {
        store::DEFAULT_ORIGIN.to_string()
    } else {
        parsed.origin
    })
}

/// 当前生效的地址是不是明文 http。地址坏了按「不是」处理：解析错误会在真正
/// 连接时报出来，不该在面板视图里变成一条误导性的安全警告。
fn origin_insecure(st: &CloudState) -> bool {
    let effective = if st.origin.trim().is_empty() {
        store::DEFAULT_ORIGIN
    } else {
        st.origin.as_str()
    };
    store::normalize_origin_loose(effective).is_ok_and(|p| p.insecure)
}

#[tauri::command]
pub fn get_cloud_state(state: State<AppState>) -> CloudView {
    cloud_view(&state)
}

/// 云端状态的只读快照。AI 管家只拿这份视图做投影，不接触 `CloudState`——
/// 那里面有设备令牌和账号令牌。
pub(crate) fn cloud_view(state: &AppState) -> CloudView {
    let st = store::load(&state.data_dir);
    view(&st, &cfg_of(state))
}

/// 用户主动选择云端功能后才登录，并在同一步完成当前设备登记。
#[tauri::command]
pub async fn cloud_login(
    app: AppHandle,
    state: State<'_, AppState>,
    email: String,
    password: String,
) -> Result<CloudView, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let st = store::load(&data_dir);
        let base = effective_origin(&st.server_origin())?;
        let session = CloudClient::new(&base, "")?.app_login(&email, &password)?;
        apply_app_session(&app, &data_dir, &base, session)?;
        let state = app.state::<AppState>();
        let st = store::load(&data_dir);
        Ok(view(&st, &cfg_of(&state)))
    })
    .await
    .map_err(|e| format!("云端登录失败: {e}"))?
}

/// 保存个人会话并补做当前设备登记。登录与自助注册成功后共用。
fn apply_app_session(
    app: &AppHandle,
    data_dir: &std::path::Path,
    base: &str,
    session: crate::cloud::client::AppSession,
) -> Result<(), String> {
    let mut st = store::load(data_dir);
    if st.paired() && !st.email.eq_ignore_ascii_case(&session.email) {
        // 会话已经建出来了，不撤销就会在服务端留一条没人认领的登录记录
        if let Ok(client) = CloudClient::new(base, &session.token) {
            let _ = client.app_logout();
        }
        return Err("这台设备已连接另一个云端账号，请先解除设备连接".into());
    }
    st.account_token = session.token;
    st.account_email = session.email.clone();
    st.account_is_admin = session.is_admin;
    st.last_error.clear();
    store::save(data_dir, &st).map_err(|e| format!("保存云端登录状态失败: {e}"))?;
    crate::install_activity::signed_in(app);
    connect_device_if_needed(app, data_dir)?;
    Ok(())
}

/// 请求向注册邮箱发送验证码。注册是否开放由云端判断，错误说明原样带回界面。
#[tauri::command]
pub async fn cloud_register_code(
    state: State<'_, AppState>,
    email: String,
) -> Result<String, String> {
    let origin = store::load(&state.data_dir).server_origin();
    let base = effective_origin(&origin)?;
    tauri::async_runtime::spawn_blocking(move || {
        CloudClient::new(&base, "")?.app_register_code(&email)
    })
    .await
    .map_err(|e| format!("发送验证码失败: {e}"))?
}

/// 邮箱验证码自助注册（云端给 free 套餐），成功后与登录一样保存会话并连接本设备。
/// `password_confirm` 旧客户端会传；新客户端界面只留一个密码框不再传，缺省按空串处理。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn cloud_register(
    app: AppHandle,
    state: State<'_, AppState>,
    email: String,
    code: String,
    password: String,
    password_confirm: Option<String>,
    terms: bool,
    referral_code: Option<String>,
) -> Result<CloudView, String> {
    let data_dir = state.data_dir.clone();
    let password_confirm = password_confirm.unwrap_or_default();
    let referral_code = referral_code.unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || {
        let st = store::load(&data_dir);
        let base = effective_origin(&st.server_origin())?;
        let session = CloudClient::new(&base, "")?.app_register_with_referral(
            &email,
            &code,
            &password,
            &password_confirm,
            terms,
            &referral_code,
        )?;
        let gift = session.register_gift.clone();
        apply_app_session(&app, &data_dir, &base, session)?;
        let state = app.state::<AppState>();
        let st = store::load(&data_dir);
        let mut out = view(&st, &cfg_of(&state));
        out.register_gift = gift;
        Ok(out)
    })
    .await
    .map_err(|e| format!("注册云端账号失败: {e}"))?
}

/// 请求向账号邮箱发送找回密码验证码。账号是否存在由云端判断，错误说明原样带回界面。
#[tauri::command]
pub async fn cloud_password_reset_code(
    state: State<'_, AppState>,
    email: String,
) -> Result<String, String> {
    let origin = store::load(&state.data_dir).server_origin();
    let base = effective_origin(&origin)?;
    tauri::async_runtime::spawn_blocking(move || {
        CloudClient::new(&base, "")?.app_password_code(&email)
    })
    .await
    .map_err(|e| format!("发送验证码失败: {e}"))?
}

/// 邮箱验证码重置密码；成功后与登录一样保存新会话并连接本设备。旧会话已由云端吊销。
#[tauri::command]
pub async fn cloud_password_reset(
    app: AppHandle,
    state: State<'_, AppState>,
    email: String,
    code: String,
    password: String,
) -> Result<CloudView, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let st = store::load(&data_dir);
        let base = effective_origin(&st.server_origin())?;
        let session = CloudClient::new(&base, "")?.app_password_reset(&email, &code, &password)?;
        apply_app_session(&app, &data_dir, &base, session)?;
        let state = app.state::<AppState>();
        let st = store::load(&data_dir);
        Ok(view(&st, &cfg_of(&state)))
    })
    .await
    .map_err(|e| format!("重置密码失败: {e}"))?
}

/// 登录成功后补做设备登记；登录凭据与后台设备令牌彼此独立。
#[tauri::command]
pub async fn cloud_connect_device(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<CloudView, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        connect_device_if_needed(&app, &data_dir)?;
        let state = app.state::<AppState>();
        let st = store::load(&data_dir);
        Ok(view(&st, &cfg_of(&state)))
    })
    .await
    .map_err(|e| format!("连接设备失败: {e}"))?
}

fn connect_device_if_needed(app: &AppHandle, data_dir: &std::path::Path) -> Result<(), String> {
    let mut st = store::load(data_dir);
    if st.paired() {
        return Ok(());
    }
    if st.account_token.is_empty() {
        return Err("请先登录云端账号".into());
    }
    let origin = st.server_origin();
    let base = effective_origin(&origin)?;
    let name = sync::default_device_name();
    let client = CloudClient::new(&base, &st.account_token)?;
    // 设备数超出套餐上限：服务端 403 的结构化原因（`error` 字段）已由客户端原样带回，直接交给界面
    let device = client.app_register_device(&name)?;
    st.token = device.token;
    st.device_id = device.device_id;
    st.cloud_tasks_only = true;
    st.email = device.email;
    st.device_name = device.name;
    st.paired_at = chrono::Utc::now().timestamp();
    st.last_error.clear();
    st.revoked_notice.clear();
    st.start_cloud_runs_at(st.paired_at);
    store::save(data_dir, &st).map_err(|e| format!("保存设备连接失败: {e}"))?;
    if let Err(error) = sync::push(app) {
        log::warn!("设备连接成功，但首次任务同步失败: {error}");
    }
    Ok(())
}

/// 退出云端账号只撤销个人会话；已授权的设备任务继续按云端计划运行。
#[tauri::command]
pub async fn cloud_logout(app: AppHandle, state: State<'_, AppState>) -> Result<CloudView, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut st = store::load(&data_dir);
        if !st.account_token.is_empty()
            && let Err(e) = CloudClient::new(&st.server_origin(), &st.account_token)
                .and_then(|client| client.app_logout())
        {
            // 断网、服务器下线时也必须能退出：本地凭据以本地清理为准，
            // 远端那条会话到期后自己失效。
            log::warn!("云端退出登录未成功，本地仍会清除会话: {e}");
        }
        st.account_token.clear();
        st.account_email.clear();
        st.account_is_admin = false;
        store::save(&data_dir, &st).map_err(|e| format!("保存退出状态失败: {e}"))?;
        let state = app.state::<AppState>();
        Ok(view(&st, &cfg_of(&state)))
    })
    .await
    .map_err(|e| format!("退出云端账号失败: {e}"))?
}

/// 读取云端中心数据；没有登录时不发网络请求。
#[tauri::command]
pub async fn get_app_cloud_dashboard(
    state: State<'_, AppState>,
) -> Result<serde_json::Value, String> {
    let st = store::load(&state.data_dir);
    if st.account_token.is_empty() {
        return Err("请先登录云端账号".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        CloudClient::new(&st.server_origin(), &st.account_token)?.app_dashboard()
    })
    .await
    .map_err(|e| format!("读取云端中心失败: {e}"))?
}

/// 确认忽略云端异常（执行记录 / 云端作业）。只转发当前账号的确认请求；
/// 旧服务端不支持该接口时返回错误，桌面端已先写本地忽略，不阻塞界面。
#[tauri::command]
pub async fn ack_app_cloud_issues(
    state: State<'_, AppState>,
    items: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let st = store::load(&state.data_dir);
    if st.account_token.is_empty() {
        return Err("请先登录云端账号".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        CloudClient::new(&st.server_origin(), &st.account_token)?.app_ack_issues(&items)
    })
    .await
    .map_err(|e| format!("忽略云端异常失败: {e}"))?
}

/// 通过个人会话触发账号下其他设备的任务。
#[tauri::command]
pub async fn trigger_remote_cloud_task(
    state: State<'_, AppState>,
    device_id: i64,
    id: String,
) -> Result<serde_json::Value, String> {
    let st = store::load(&state.data_dir);
    if st.account_token.is_empty() {
        return Err("请先登录云端账号".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        CloudClient::new(&st.server_origin(), &st.account_token)?.app_trigger_task(device_id, &id)
    })
    .await
    .map_err(|e| format!("触发远程任务失败: {e}"))?
}

/// 直接提交当前云端任务到云端队列；任务范围会由设备令牌再次校验。
#[tauri::command]
pub async fn trigger_cloud_task(
    state: State<'_, AppState>,
    id: String,
) -> Result<CloudTrigger, String> {
    let data_dir = state.data_dir.clone();
    let is_cloud = state
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .tasks
        .iter()
        .any(|task| task.id == id && task.cloud);
    if cfg_of(&state).handoffs.get(&id).is_some_and(|h| h.pending) {
        return Err("执行位置等待同步".into());
    }
    if !is_cloud {
        return Err("这项任务当前不由云端执行".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let st = store::load(&data_dir);
        if !st.paired() {
            return Err("请先登录并连接云端".into());
        }
        CloudClient::new(&st.server_origin(), &st.token)?.trigger_cloud_task(&id)
    })
    .await
    .map_err(|e| format!("触发云端任务失败: {e}"))?
}

/// 保存自定义地址。空串 = 恢复默认。已连接时不允许换服务器：令牌是那台服务器的。
///
/// 明文 http 的非回环地址也接受（自建服务器早期联调），但会在控制台留一条警告。
/// 桌面端用 Bearer 令牌而不是 Cookie，所以这不会让浏览器丢 Cookie，
/// 代价只是令牌在链路上明文可见。
#[tauri::command]
pub fn set_cloud_origin(state: State<AppState>, origin: String) -> Result<CloudView, String> {
    let parsed = store::normalize_origin_loose(&origin)?;
    if parsed.insecure {
        log::warn!(
            "云端地址是明文 http（{}）：令牌会在网络上裸传，仅用于内测",
            parsed.origin
        );
    }
    let origin = parsed.origin;
    let mut st = store::load(&state.data_dir);
    if st.paired() && effective_origin(&origin)? != st.server_origin() {
        return Err("已连接时不能换服务器，请先断开".into());
    }
    st.origin = origin;
    store::save(&state.data_dir, &st).map_err(|e| format!("保存云端设置失败: {e}"))?;
    Ok(view(&st, &cfg_of(&state)))
}

/// 只读测试：连上之后核对服务类型与接口版本，不碰账号。
#[tauri::command]
pub async fn test_cloud(origin: String) -> Result<Meta, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let base = effective_origin(&origin)?;
        let client = CloudClient::new(&base, "")?;
        let meta = client.meta()?;
        if meta.service != "timerbox-cloud" {
            return Err("这个地址不是 TimerBox 云端".into());
        }
        if meta.api_version != 1 {
            return Err(format!(
                "云端版本 {} 的 API {} 与桌面端不兼容，当前需要 API 1",
                meta.version, meta.api_version
            ));
        }
        Ok(meta)
    })
    .await
    .map_err(|e| format!("测试连接失败: {e}"))?
}

#[tauri::command]
pub async fn pair_device(
    app: AppHandle,
    state: State<'_, AppState>,
    origin: String,
    code: String,
    name: String,
) -> Result<CloudView, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let base = effective_origin(&origin)?;
        let origin = store::normalize_origin_loose(&origin)?.origin;
        let mut st = store::load(&data_dir);
        if st.paired() {
            return Err("已经连接过了，先断开再换设备".into());
        }
        let code = store::normalize_code(&code);
        if code.is_empty() {
            return Err("请填写网页上生成的配对码".into());
        }
        let name = if name.trim().is_empty() {
            sync::default_device_name()
        } else {
            name.trim().to_string()
        };
        let client = CloudClient::new(&base, "")?;
        let paired = client.pair(&code, &name)?;

        st.origin = origin;
        st.token = paired.token;
        st.device_id = paired.device_id;
        st.cloud_tasks_only = false;
        st.email = paired.email;
        st.device_name = name;
        st.paired_at = chrono::Utc::now().timestamp();
        st.last_error.clear();
        // 上一次被吊销留下的说明到这里为止：已经重新连上了
        st.revoked_notice.clear();
        // 云端执行的结果从这一刻开始读：更早的不是这台设备托付给云端跑出来的，不回放
        st.start_cloud_runs_at(st.paired_at);
        store::save(&data_dir, &st).map_err(|e| format!("保存设备令牌失败: {e}"))?;
        log::info!("已连接云端 {}（设备 {}）", st.server_origin(), st.device_id);

        // 立刻推一次快照。失败只记状态：配对本身已经成功，不该回滚。
        if let Err(e) = sync::push(&app) {
            log::warn!("配对后首次同步失败: {e}");
        }
        let st = store::load(&data_dir);
        Ok(view(&st, &cfg_of(&app.state::<AppState>())))
    })
    .await
    .map_err(|e| format!("配对失败: {e}"))?
}

/// 开关某个任务的「由云端执行」。
///
/// 开启要先把凭据交给自己的云端（站点签到会开一次无头浏览器读会话，要等几秒），
/// 所以放到阻塞线程池：同步命令会占住这次 IPC 调用直到做完，期间前端其它 invoke
/// 只能排队。开启要求已经连接云端；关闭不要求 —— 断开之后任务也得能改回本地执行，
/// 否则它就成了云端不跑、本地也不跑。
#[tauri::command]
pub async fn set_task_cloud(
    app: AppHandle,
    id: String,
    enabled: bool,
    activate: Option<bool>,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        if enabled {
            creds::enable(&app, &id, activate.unwrap_or(false))
                .map_err(|e| format!("开启云端执行失败：{e}"))
        } else {
            creds::disable(&app, &id)
        }
    })
    .await
    .map_err(|e| format!("设置云端执行失败: {e}"))?
}

/// 等待交接完成后才清掉设备令牌。
#[tauri::command]
pub async fn unpair_device(app: AppHandle) -> Result<CloudView, String> {
    tauri::async_runtime::spawn_blocking(move || {
        // 令牌还有用的最后机会：过了这一步，服务器上的凭据这台电脑就删不到了
        creds::before_unpair(&app)?;
        let state = app.state::<AppState>();
        let st = store::load(&state.data_dir);
        let next = store::disconnected(&st);
        store::save(&state.data_dir, &next).map_err(|e| format!("断开失败: {e}"))?;
        log::info!("已断开云端连接");
        Ok(view(&next, &cfg_of(&state)))
    })
    .await
    .map_err(|e| format!("断开失败: {e}"))?
}

/// 重新上传「由云端执行」的凭据：设置页与任务卡上的「重新上传」走这条路。
///
/// 上次上传失败（断网、站点会话过期、密码填错）之后，提示会一直留在面板上；
/// 用户改好了就点这里，不必把每个任务关掉再开一次。站点会话要开一次无头浏览器，
/// 所以放到阻塞线程池。能传的都会传，失败的原因留在 `cred_error` 上。
#[tauri::command]
pub async fn retry_cloud_credentials(app: AppHandle) -> Result<CloudView, String> {
    tauri::async_runtime::spawn_blocking(move || {
        creds::reupload_all(&app)?;
        let state = app.state::<AppState>();
        let st = store::load(&state.data_dir);
        Ok(view(&st, &cfg_of(&state)))
    })
    .await
    .map_err(|e| format!("重新上传失败: {e}"))?
}

#[tauri::command]
pub async fn sync_now(app: AppHandle, state: State<'_, AppState>) -> Result<CloudView, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if !store::load(&data_dir).paired() {
            return Err("还没有连接云端".into());
        }
        sync::push(&app)?;
        let st = store::load(&data_dir);
        Ok(view(&st, &cfg_of(&app.state::<AppState>())))
    })
    .await
    .map_err(|e| format!("同步失败: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Account;

    fn zepp_config(user: &str) -> AppConfig {
        let mut cfg = AppConfig {
            accounts: vec![Account {
                id: config::new_account_id(),
                user: user.into(),
                password: "pw".into(),
                enabled: true,
            }],
            ..AppConfig::with_step_fixture()
        };
        let account_id = cfg.accounts[0].id.clone();
        if let TaskSpec::ZeppStep {
            account_id: bound, ..
        } = &mut cfg.tasks[0].spec
        {
            *bound = account_id;
        }
        cfg.tasks[0].cloud = true;
        cfg
    }

    /// 任务卡要知道「云端手里是哪个账号」。没传过时只有本地的那个；传过一次之后
    /// 两个可能不一致 —— 那正是「本地换了账号、云端还没更新」的样子。
    #[test]
    fn the_card_sees_which_account_the_cloud_holds() {
        let cfg = zepp_config("13800138000");
        let mut st = CloudState::default();

        let creds = creds_view(&cfg, &st);
        assert_eq!(creds.len(), 1);
        assert_eq!(creds[0].task_id, cfg.tasks[0].id);
        assert_eq!(creds[0].label, "", "没传过就没有云端账号");
        assert_eq!(creds[0].current, config::mask_user("13800138000"));

        let key = creds::CredentialKey::of(&cfg.tasks[0], &st);
        st.cred_labels
            .insert(key.slug(), config::mask_user("13900139000"));
        let creds = creds_view(&cfg, &st);
        assert_eq!(creds[0].label, "139***9000");
        assert_ne!(
            creds[0].label, creds[0].current,
            "本地换了账号，卡片要看得出来"
        );

        // 关掉云端执行的任务不该出现在这行提示里
        let mut local = zepp_config("13800138000");
        local.tasks[0].cloud = false;
        assert!(creds_view(&local, &st).is_empty());
    }

    /// 每份凭据的问题拼成一行给面板看；没有问题时是空串（面板据此不显示那一行）。
    #[test]
    fn credential_problems_are_joined_for_the_panel() {
        let cfg = zepp_config("13800138000");
        let mut st = CloudState::default();
        assert_eq!(view(&st, &cfg).cred_error, "");

        st.cred_issues
            .insert("zepp-account:default".into(), "刷步账号信息没有更新".into());
        st.cred_issues
            .insert("newapi-token:conn-1".into(), "站点会话没有更新".into());
        let line = view(&st, &cfg).cred_error;
        assert!(line.contains("刷步账号信息没有更新"), "{line}");
        assert!(line.contains("站点会话没有更新"), "{line}");
        assert!(line.contains('；'), "多条问题合成一句，别挤在一起");
    }
}
