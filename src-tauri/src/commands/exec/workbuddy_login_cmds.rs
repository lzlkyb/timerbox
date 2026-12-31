//! WorkBuddy 登录与续期命令。
//!
//! 用户不该去浏览器里翻访问令牌。这里按官方桌面端的方式走：
//! 申请 state → 交给系统浏览器打开登录页 → 后台轮询直到用户登完 → 存进本机加密凭据文件。
//!
//! 为什么用系统浏览器而不是内嵌窗口：
//! - 登录页里还有 Keycloak iframe、企业微信扫码等入口，内嵌窗口要逐个适配；
//! - 系统浏览器是用户已登录的真实环境，不用处理 UA / 三方 Cookie；
//! - 我们不需要接管任何回调 —— 判定归服务端，靠 state 轮询，没有任何 code 要换。
//!
//! 凭据落点：与手工令牌共用同一份本机加密存储（`daily_store`，键是任务 id），
//! 内容是整段 JSON。整份授权约 6.5 KB，超过 Windows 凭据管理器的单条上限，
//! 所以不能放进系统凭据库。

use super::*;
use crate::commands::TaskCreatePlan;
use crate::daily::{Site, WorkbuddyAuth};
use crate::workbuddy_login;
use serde::Serialize;
use std::time::Duration;

/// 登录会话的有效期与轮询节奏由前端掌握：前端拿着 state 每两秒问一次，
/// 5 分钟没登完就放弃。后端不重复实现计时器 —— 一次多余的定时器只会
/// 让「前端以为还在等、后端已经放弃」这种错位更难查。
fn login_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| "网络初始化失败".into())
}

/// 交给前端的登录会话：打开这个地址，然后轮询 [`poll_workbuddy_login`]。
#[derive(Serialize)]
pub struct WorkbuddyLoginStart {
    pub site: String,
    /// 系统浏览器要打开的地址
    pub url: String,
    /// 轮询用的会话标识，前端原样回传
    state: String,
}

#[tauri::command]
pub async fn start_workbuddy_login(site: Site) -> Result<WorkbuddyLoginStart, String> {
    if !site.is_workbuddy() {
        return Err("这个站点不支持登录".into());
    }
    let client = login_client()?;
    let start = workbuddy_login::start(&client, site)
        .await
        .map_err(|e| format!("{e:#}"))?;
    // 直接交给系统浏览器：用户在哪里登录都行，判定归服务端。
    tauri_plugin_opener::open_url(start.url.clone(), None::<&str>)
        .map_err(|_| "无法打开浏览器，请手动访问上面的地址")?;
    Ok(WorkbuddyLoginStart {
        site: site.id().to_string(),
        url: start.url,
        state: start.state,
    })
}

/// 轮询一次。还没登完返回 `{ done: false }`，前端过两秒再问。
#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum WorkbuddyLoginPoll {
    /// 用户还没在页面上完成
    Pending,
    /// 登录成功。此时凭据**还没落盘**，要接着调 `commit_workbuddy_login`
    Ready {
        name: String,
        email: String,
        account_type: String,
        /// 令牌到期时间（Unix 秒），0 表示未知
        expires_at: i64,
    },
    /// 失败了，前端展示原因并让用户重试
    Failed { reason: String },
}

/// 登录成功后、落盘前的暂存。放内存里，进程退出就没了 —— 凭据不该在
/// 「还没确认要不要用」的时候落到磁盘上。
static PENDING: Mutex<Option<(String, WorkbuddyAuth)>> = Mutex::new(None);

#[tauri::command]
pub async fn poll_workbuddy_login(site: Site, state: String) -> Result<WorkbuddyLoginPoll, String> {
    if !site.is_workbuddy() {
        return Err("这个站点不支持登录".into());
    }
    if state.is_empty() || state.len() > 2048 {
        return Err("登录会话无效".into());
    }
    let client = login_client()?;
    match workbuddy_login::poll(&client, site, &state).await {
        Ok(workbuddy_login::Poll::Pending) => Ok(WorkbuddyLoginPoll::Pending),
        Ok(workbuddy_login::Poll::Done(done)) => {
            let name = if done.name.is_empty() {
                done.email.clone()
            } else {
                done.name.clone()
            };
            let expires_at = done.auth.expires_at;
            let key = format!("{}:{state}", site.id());
            *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some((key, done.auth.clone()));
            Ok(WorkbuddyLoginPoll::Ready {
                name,
                email: done.email,
                account_type: done.account_type,
                expires_at,
            })
        }
        Err(e) => Ok(WorkbuddyLoginPoll::Failed {
            reason: format!("{e:#}"),
        }),
    }
}

/// 把登录结果写进目标任务的凭据槽。
///
/// 与手工绑定走同一套三段式：锁内校验 → 锁外写凭据 → 锁内提交。区别只有一处：
/// 这里写入的是整段 JSON（含 uid / domain / refreshToken），不是裸令牌。
#[tauri::command]
pub async fn commit_workbuddy_login(
    app: AppHandle,
    site: Site,
    state: String,
    alias: String,
    target: Option<String>,
    plan: Option<TaskCreatePlan>,
) -> Result<String, String> {
    if !site.is_workbuddy() {
        return Err("这个站点不支持登录".into());
    }
    let key = format!("{}:{state}", site.id());
    let auth = {
        let slot = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        match slot.as_ref() {
            Some((k, auth)) if *k == key => auth.clone(),
            _ => return Err("登录结果已过期，请重新登录".into()),
        }
    };
    let saved = serde_json::to_string(&auth).map_err(|_| "登录结果无法保存".to_string())?;
    let id = tauri::async_runtime::spawn_blocking(move || {
        bind_daily_auth(&app, site, &alias, target.as_deref(), &saved, plan.as_ref())
    })
    .await
    .map_err(|_| "保存失败".to_string())??;
    // 落盘成功才清暂存：失败时用户可以直接重试，不用重新走一遍登录。
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = None;
    Ok(id)
}

#[derive(Serialize)]
pub struct WorkbuddyLoginState {
    days_left: Option<i64>,
    receipt_account_key: Option<String>,
}

/// 用现有本机凭据计算账号页所需字段，不请求上游，也不返回凭据。
#[tauri::command]
pub async fn workbuddy_login_state(
    app: AppHandle,
    task_id: String,
) -> Result<Option<WorkbuddyLoginState>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let site = state
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tasks
            .iter()
            .find_map(|task| match task.spec {
                TaskSpec::DailyCheckin { site } if task.id == task_id && site.is_workbuddy() => {
                    Some(site)
                }
                _ => None,
            })?;
        let saved = load_token(&state.data_dir, &task_id).ok()?;
        let auth = serde_json::from_str::<WorkbuddyAuth>(&saved).ok()?;
        Some(WorkbuddyLoginState {
            days_left: auth
                .expires_in(chrono::Utc::now().timestamp())
                .map(|left| left.max(0) / 86_400),
            receipt_account_key: auth.receipt_account_key(site),
        })
    })
    .await
    .map_err(|_| "读取 WorkBuddy 授权失败".into())
}
