//! 云端连接的界面命令：读状态、改地址、测试、配对、断开、立即同步。

use serde::Serialize;
use tauri::{AppHandle, Manager, State};

use crate::app_state::AppState;
use crate::cloud::client::{CloudClient, Meta};
use crate::cloud::creds;
use crate::cloud::store::{self, CloudState};
use crate::cloud::sync;

#[derive(Serialize)]
pub struct CloudView {
    /// 用户自定义地址；空串表示用默认
    pub origin: String,
    /// 编译进二进制的官方地址
    pub default_origin: String,
    pub paired: bool,
    pub email: String,
    pub device_name: String,
    pub device_id: i64,
    pub last_sync: i64,
    pub last_error: String,
    /// 云端不再认这台电脑之后留下的说明；重新配对时清掉
    pub revoked_notice: String,
}

fn view(st: &CloudState) -> CloudView {
    CloudView {
        origin: st.origin.clone(),
        default_origin: store::DEFAULT_ORIGIN.to_string(),
        paired: st.paired(),
        email: st.email.clone(),
        device_name: st.device_name.clone(),
        device_id: st.device_id,
        last_sync: st.last_sync,
        last_error: st.last_error.clone(),
        revoked_notice: st.revoked_notice.clone(),
    }
}

fn effective_origin(origin: &str) -> Result<String, String> {
    let normalized = store::normalize_origin(origin)?;
    Ok(if normalized.is_empty() {
        store::DEFAULT_ORIGIN.to_string()
    } else {
        normalized
    })
}

#[tauri::command]
pub fn get_cloud_state(state: State<AppState>) -> CloudView {
    view(&store::load(&state.data_dir))
}

/// 保存自定义地址。空串 = 恢复默认。已连接时不允许换服务器：令牌是那台服务器的。
#[tauri::command]
pub fn set_cloud_origin(state: State<AppState>, origin: String) -> Result<CloudView, String> {
    let origin = store::normalize_origin(&origin)?;
    let mut st = store::load(&state.data_dir);
    if st.paired() && effective_origin(&origin)? != st.server_origin() {
        return Err("已连接时不能换服务器，请先断开".into());
    }
    st.origin = origin;
    store::save(&state.data_dir, &st).map_err(|e| format!("保存云端设置失败: {e}"))?;
    Ok(view(&st))
}

/// 只读测试：连上之后核对服务类型与接口版本，不碰账号。
#[tauri::command]
pub async fn test_cloud(origin: String) -> Result<Meta, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let base = effective_origin(&origin)?;
        let client = CloudClient::new(&base, "")?;
        let meta = client.meta()?;
        if meta.api_version != 1 {
            return Err(format!(
                "服务端接口版本 {} 与桌面端不兼容",
                meta.api_version
            ));
        }
        if meta.service != "timerbox-cloud" {
            return Err("这个地址不是 TimerBox 云端".into());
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
        let origin = store::normalize_origin(&origin)?;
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
        Ok(view(&store::load(&data_dir)))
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
pub async fn set_task_cloud(app: AppHandle, id: String, enabled: bool) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        if enabled {
            creds::enable(&app, &id).map_err(|e| format!("开启云端执行失败：{e}"))
        } else {
            creds::disable(&app, &id)
        }
    })
    .await
    .map_err(|e| format!("设置云端执行失败: {e}"))?
}

/// 断开：先收尾 —— 由云端执行的任务改回本地执行、传上去的凭据从服务器上删掉 ——
/// 再清掉令牌与账号信息。用户填的地址保留，方便再连别的服务器。
///
/// 收尾要联网，所以放到阻塞线程池。没收干净也不拦着断开（服务器可能已经不在了）：
/// 断开照常完成，没做完的部分作为错误报给界面，界面随即重读状态。
#[tauri::command]
pub async fn unpair_device(app: AppHandle) -> Result<CloudView, String> {
    tauri::async_runtime::spawn_blocking(move || {
        // 令牌还有用的最后机会：过了这一步，服务器上的凭据这台电脑就删不到了
        let leftover = creds::before_unpair(&app).err();
        let state = app.state::<AppState>();
        let st = store::load(&state.data_dir);
        let next = store::disconnected(&st);
        store::save(&state.data_dir, &next).map_err(|e| format!("断开失败: {e}"))?;
        log::info!("已断开云端连接");
        match leftover {
            Some(leftover) => Err(leftover),
            None => Ok(view(&next)),
        }
    })
    .await
    .map_err(|e| format!("断开失败: {e}"))?
}

#[tauri::command]
pub async fn sync_now(app: AppHandle, state: State<'_, AppState>) -> Result<CloudView, String> {
    let data_dir = state.data_dir.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if !store::load(&data_dir).paired() {
            return Err("还没有连接云端".into());
        }
        sync::push(&app)?;
        Ok(view(&store::load(&data_dir)))
    })
    .await
    .map_err(|e| format!("同步失败: {e}"))?
}
