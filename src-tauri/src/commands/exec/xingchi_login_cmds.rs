//! 星驰（sub2api）应用内授权窗口。
//!
//! 星驰登录接口挂着 Cloudflare Turnstile，服务端没有纯 HTTP 登录的路；但它的
//! `refresh_token` 是滚动续期的长期凭据，所以只需要让用户登录一次。
//!
//! 以前这一步要用户自己去浏览器登录、开开发者工具从 localStorage 复制
//! `refresh_token`。现在由应用自己开一个隔离配置目录的有头浏览器窗口打开登录页，
//! 用户在窗口里正常登录（人机验证由他本人过），程序通过调试协议读同源
//! localStorage 里的 `refresh_token`，拿到就关窗、续期验活、暂存。
//!
//! 会话分三段，与 WorkBuddy 登录一致：
//! - [`start_xingchi_login`]：起后台线程，开窗口、等令牌；
//! - [`poll_xingchi_login`]：前端每两秒问一次，拿到 `ready` 后自动提交；
//! - [`commit_xingchi_login`]：把暂存的凭据写进任务（新建或更新授权）；
//! - [`cancel_xingchi_login`]：用户取消，关掉窗口、丢弃结果。
//!
//! 隔离配置目录在流程结束后一律删除：令牌已经进了本机加密凭据，没必要把
//! 一份带登录态的浏览器配置留在磁盘上。

use super::*;
use crate::checkin::browser::{self, Browser, LaunchOptions};
use crate::commands::TaskCreatePlan;
use crate::daily::{self, Api, Site, State};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// 星驰网页登录入口。
const LOGIN_URL: &str = "https://api.xingchiapi.com/login";
/// 等用户完成登录的时限，与前端轮询期限对齐。
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
/// 读 localStorage 的间隔：太密没必要，太疏用户会盯着窗口多等。
const POLL_EVERY: Duration = Duration::from_millis(700);

/// 在登录页里读 `refresh_token`。跨域/空白页访问 localStorage 会抛异常，
/// 这里吞掉返回空串，由下一轮再读。
const READ_TOKEN_JS: &str = r#"(() => {
  try {
    const token = localStorage.getItem("refresh_token");
    return typeof token === "string" ? token : "";
  } catch (error) {
    return "";
  }
})()"#;

/// 交给前端的登录会话：拿着这个 `state` 轮询 [`poll_xingchi_login`]。
#[derive(Serialize)]
pub struct XingchiLoginStart {
    state: String,
}

/// 轮询一次的结果。
#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum XingchiLoginPoll {
    Pending,
    /// 登录成功。此时凭据**还没落盘**，要接着调 [`commit_xingchi_login`]。
    Ready {
        login: String,
        expires_at: i64,
    },
    Failed {
        reason: String,
    },
}

enum Phase {
    Waiting,
    Ready {
        /// 整份 [`crate::xingchi_login::XingchiAuth`] 的 JSON
        packed: String,
        login: String,
        expires_at: i64,
    },
    Failed(String),
}

struct Slot {
    state: String,
    cancel: Arc<AtomicBool>,
    phase: Phase,
}

static SESSION: Mutex<Option<Slot>> = Mutex::new(None);

fn lock() -> MutexGuard<'static, Option<Slot>> {
    SESSION.lock().unwrap_or_else(|e| e.into_inner())
}

/// 打开应用内授权窗口并开始等待登录。
#[tauri::command]
pub fn start_xingchi_login(app: AppHandle) -> Result<XingchiLoginStart, String> {
    let state_app = app.state::<AppState>();
    if state_app.installing.load(Ordering::SeqCst) {
        return Err("正在安装更新，请重启后再授权账号".into());
    }
    let data_dir = state_app.data_dir.clone();
    let state = uuid::Uuid::new_v4().simple().to_string();
    let profile_id = format!("xingchi-login-{state}");
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut slot = lock();
        if slot
            .as_ref()
            .is_some_and(|s| matches!(s.phase, Phase::Waiting))
        {
            return Err("已有星驰登录正在进行，请先完成或取消".into());
        }
        *slot = Some(Slot {
            state: state.clone(),
            cancel: Arc::clone(&cancel),
            phase: Phase::Waiting,
        });
    }
    let worker_state = state.clone();
    let spawned = std::thread::Builder::new()
        .name("xingchi-login".into())
        .spawn(move || {
            let result = run_login(&data_dir, &profile_id, &cancel);
            if let Err(e) = browser::remove_profile(&data_dir, &profile_id) {
                log::warn!("清理星驰登录配置目录失败: {e}");
            }
            let mut slot = lock();
            if let Some(cur) = slot.as_mut().filter(|s| s.state == worker_state) {
                cur.phase = match result {
                    Ok((packed, login, expires_at)) => Phase::Ready {
                        packed,
                        login,
                        expires_at,
                    },
                    Err(reason) => Phase::Failed(reason),
                };
            }
        });
    if spawned.is_err() {
        *lock() = None;
        return Err("无法启动登录线程".into());
    }
    Ok(XingchiLoginStart { state })
}

/// 轮询一次。还没登完返回 `pending`，前端过两秒再问。
#[tauri::command]
pub fn poll_xingchi_login(state: String) -> Result<XingchiLoginPoll, String> {
    if state.is_empty() || state.len() > 128 {
        return Err("登录会话无效".into());
    }
    let slot = lock();
    match slot.as_ref().filter(|s| s.state == state) {
        Some(cur) => Ok(match &cur.phase {
            Phase::Waiting => XingchiLoginPoll::Pending,
            Phase::Ready {
                login, expires_at, ..
            } => XingchiLoginPoll::Ready {
                login: login.clone(),
                expires_at: *expires_at,
            },
            Phase::Failed(reason) => XingchiLoginPoll::Failed {
                reason: reason.clone(),
            },
        }),
        None => Ok(XingchiLoginPoll::Failed {
            reason: "登录会话已失效，请重新登录".into(),
        }),
    }
}

/// 把登录结果写进目标任务（新建任务或更新已有授权）。
#[tauri::command]
pub async fn commit_xingchi_login(
    app: AppHandle,
    state: String,
    alias: String,
    target: Option<String>,
    plan: Option<TaskCreatePlan>,
) -> Result<String, String> {
    let packed = {
        let slot = lock();
        match slot.as_ref().filter(|s| s.state == state) {
            Some(cur) => match &cur.phase {
                Phase::Ready { packed, .. } => packed.clone(),
                Phase::Waiting => return Err("登录尚未完成".into()),
                Phase::Failed(_) => return Err("登录未成功，请重新登录".into()),
            },
            None => return Err("登录结果已过期，请重新登录".into()),
        }
    };
    let id = tauri::async_runtime::spawn_blocking(move || {
        bind_daily_auth(
            &app,
            Site::Xingchi,
            &alias,
            target.as_deref(),
            &packed,
            plan.as_ref(),
        )
    })
    .await
    .map_err(|_| "保存失败".to_string())??;
    // 落盘成功才清暂存：失败时用户可以直接重试，不用重新登录。
    let mut slot = lock();
    if slot.as_ref().is_some_and(|s| s.state == state) {
        *slot = None;
    }
    Ok(id)
}

/// 取消登录：标记取消并清空会话。后台线程看到标记会关掉窗口并清理配置目录。
#[tauri::command]
pub fn cancel_xingchi_login() -> Result<(), String> {
    let mut slot = lock();
    if let Some(cur) = slot.as_ref() {
        cur.cancel.store(true, Ordering::SeqCst);
    }
    *slot = None;
    Ok(())
}

/// 后台线程主体：开窗口等令牌 → 关窗 → 续期验活 → 交出整份凭据。
fn run_login(
    data_dir: &Path,
    profile_id: &str,
    cancel: &AtomicBool,
) -> Result<(String, String, i64), String> {
    let token = capture_refresh_token(data_dir, profile_id, cancel)?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| "网络初始化失败".to_string())?;
    let auth = tauri::async_runtime::block_on(async {
        let fresh = crate::xingchi_login::XingchiAuth {
            refresh_token: token,
            ..Default::default()
        };
        // 绑定时就续一次：既验证令牌有效，也顺手拿到 access_token 与账号标识。
        let next = crate::xingchi_login::renew(&client, Site::Xingchi, &fresh)
            .await
            .map_err(|e| format!("{e:#}"))?;
        // 自检：确认这份授权真能读到今日签到状态，而不是等到第一次执行才发现不行。
        let status = Api::new(Site::Xingchi, client.clone(), &next.token)
            .status()
            .await;
        if !matches!(status, State::Ready | State::Signed) {
            return Err(format!("星驰授权校验未通过：{}", status.detail()));
        }
        Ok::<_, String>(next)
    })?;
    let packed = serde_json::to_string(&auth).map_err(|_| "凭据格式错误".to_string())?;
    Ok((packed, auth.login, auth.expires_at))
}

/// 开有头窗口打开登录页，轮询 localStorage 等 `refresh_token` 出现。
/// 拿到后立刻关窗（把会话收尾），返回令牌。
fn capture_refresh_token(
    data_dir: &Path,
    profile_id: &str,
    cancel: &AtomicBool,
) -> Result<String, String> {
    let profile_dir = browser::profile_dir(data_dir, profile_id);
    let mut browser = Browser::open_temporary(&LaunchOptions {
        profile_dir: &profile_dir,
        // 必须是有头窗口：人机验证要用户本人过
        headless: false,
        user_agent: None,
        // 跟随系统代理：不少用户只能靠代理打开星驰
        no_proxy: false,
    })
    .map_err(|e| format!("无法启动授权窗口：{e}"))?;
    let outcome = watch(&mut browser, cancel);
    browser.close();
    outcome
}

fn watch(browser: &mut Browser, cancel: &AtomicBool) -> Result<String, String> {
    let (session, _) = browser
        .main_page()
        .map_err(|e| format!("无法打开授权页面：{e}"))?;
    browser
        .cdp
        .send(Some(&session), "Page.navigate", json!({ "url": LOGIN_URL }));
    let deadline = Instant::now() + LOGIN_TIMEOUT;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err("已取消登录".into());
        }
        if browser.cdp.is_closed() {
            return Err("授权窗口已关闭".into());
        }
        if Instant::now() >= deadline {
            return Err("等待登录超时，请重新点击登录".into());
        }
        let probe = browser.cdp.call(
            Some(&session),
            "Runtime.evaluate",
            json!({ "expression": READ_TOKEN_JS, "returnByValue": true }),
            Duration::from_secs(5),
        );
        match probe {
            Ok(value) => {
                if let Some(token) = value.pointer("/result/value").and_then(Value::as_str)
                    && daily::valid(token.trim())
                {
                    return Ok(token.trim().to_string());
                }
            }
            // 页面跳转那一刻执行上下文会被销毁，这一轮读不到就等下一轮
            Err(e) => log::debug!("读取星驰登录状态失败（稍后重试）: {e}"),
        }
        std::thread::sleep(POLL_EVERY);
    }
}
