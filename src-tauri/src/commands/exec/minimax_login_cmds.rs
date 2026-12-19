//! MiniMax Code 设备授权（OAuth 2.0 device flow）登录命令。
//!
//! MiniMax Code 走官方 OAuth 授权，不读取桌面端本地凭据、不接触任何客户端文件：
//! - [`start_minimax_login`]：向 MiniMax 账号服务申请设备码，返回 `user_code` 与
//!   浏览器确认地址，由系统浏览器打开；
//! - [`poll_minimax_login`]：前端每隔几秒问一次，用户确认后换到 `access_token` +
//!   `refresh_token`，再用新令牌查一次签到状态做自检；
//! - [`commit_minimax_login`]：把凭据写进任务（新建或更新授权）；
//! - [`cancel_minimax_login`]：用户取消，清掉会话。
//!
//! 凭据落点与 WorkBuddy / 星驰一致：本机加密存储（`daily_store`，键是任务 id），
//! 内容是整段 JSON。轮换的 refresh_token 由执行器在续期后写回。

use super::*;
use crate::commands::TaskCreatePlan;
use crate::daily::{Api, Site, State};
use crate::minimax_login::{self, ACCOUNT_ORIGIN};
use serde::Serialize;

/// 交给前端的登录会话：打开 `url` 并输入 `user_code`，然后轮询。
#[derive(Serialize)]
pub struct MinimaxLoginStart {
    state: String,
    user_code: String,
    url: String,
    /// 建议轮询间隔（秒），来自服务端 `interval`
    interval: u64,
    /// 设备码有效期（秒）
    expires_in: u64,
}

/// 轮询一次的结果。
#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum MinimaxLoginPoll {
    /// 用户还没在页面上确认；`interval` 是下一次轮询前应等待的秒数
    Pending {
        interval: u64,
    },
    /// 授权成功且自检通过。此时凭据**还没落盘**，要接着调 [`commit_minimax_login`]。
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
        packed: String,
        login: String,
        expires_at: i64,
    },
    Failed(String),
}

struct Slot {
    state: String,
    device_code: String,
    verifier: String,
    /// 当前轮询间隔（秒），来自服务端 `interval`；收到 `slow_down` 时按 RFC 8628 加 5 秒
    interval: u64,
    phase: Phase,
}

static SESSION: Mutex<Option<Slot>> = Mutex::new(None);

fn lock() -> MutexGuard<'static, Option<Slot>> {
    SESSION.lock().unwrap_or_else(|e| e.into_inner())
}

fn oauth_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| "网络初始化失败".into())
}

/// 申请设备码并交给前端：用户到浏览器输入 `user_code` 确认授权。
#[tauri::command]
pub async fn start_minimax_login() -> Result<MinimaxLoginStart, String> {
    let client = oauth_client()?;
    let start = minimax_login::start_device(&client, ACCOUNT_ORIGIN)
        .await
        .map_err(|e| format!("{e:#}"))?;
    let state = uuid::Uuid::new_v4().simple().to_string();
    // 没有外部窗口或后台线程要收尾，新会话直接替换旧会话即可。
    *lock() = Some(Slot {
        state: state.clone(),
        device_code: start.device_code,
        verifier: start.verifier,
        interval: start.interval_secs.max(1),
        phase: Phase::Waiting,
    });
    Ok(MinimaxLoginStart {
        state,
        user_code: start.user_code,
        url: start.verification_uri,
        interval: start.interval_secs,
        expires_in: start.expires_in_secs,
    })
}

/// 轮询一次授权结果。还没确认返回 `pending`，前端隔 `interval` 秒再问。
#[tauri::command]
pub async fn poll_minimax_login(state: String) -> Result<MinimaxLoginPoll, String> {
    if state.is_empty() || state.len() > 128 {
        return Err("登录会话无效".into());
    }
    // 先看会话是否已有结论：已出结果就直接回报，不再多发一次换令牌请求。
    enum Stage {
        Done(MinimaxLoginPoll),
        Poll {
            device_code: String,
            verifier: String,
            interval: u64,
        },
        Gone,
    }
    let stage = {
        let slot = lock();
        match slot.as_ref().filter(|s| s.state == state) {
            Some(cur) => match &cur.phase {
                Phase::Waiting => Stage::Poll {
                    device_code: cur.device_code.clone(),
                    verifier: cur.verifier.clone(),
                    interval: cur.interval,
                },
                Phase::Ready {
                    login, expires_at, ..
                } => Stage::Done(MinimaxLoginPoll::Ready {
                    login: login.clone(),
                    expires_at: *expires_at,
                }),
                Phase::Failed(reason) => Stage::Done(MinimaxLoginPoll::Failed {
                    reason: reason.clone(),
                }),
            },
            None => Stage::Gone,
        }
    };
    let (device_code, verifier, interval) = match stage {
        Stage::Done(poll) => return Ok(poll),
        Stage::Gone => {
            return Ok(MinimaxLoginPoll::Failed {
                reason: "登录会话已失效，请重新登录".into(),
            });
        }
        Stage::Poll {
            device_code,
            verifier,
            interval,
        } => (device_code, verifier, interval),
    };

    let client = oauth_client()?;
    let now = chrono::Utc::now().timestamp();
    let outcome =
        minimax_login::poll_device(&client, ACCOUNT_ORIGIN, &device_code, &verifier, now).await;
    let poll = match outcome {
        Ok(minimax_login::DevicePoll::Pending) => {
            return Ok(MinimaxLoginPoll::Pending { interval });
        }
        Ok(minimax_login::DevicePoll::SlowDown) => {
            // RFC 8628：收到 slow_down 后后续轮询间隔加 5 秒，避免被上游判成滥用
            let next = interval.saturating_add(5);
            let mut slot = lock();
            if let Some(cur) = slot.as_mut().filter(|s| s.state == state) {
                cur.interval = next;
            }
            return Ok(MinimaxLoginPoll::Pending { interval: next });
        }
        Ok(minimax_login::DevicePoll::Denied(reason)) => MinimaxLoginPoll::Failed { reason },
        Ok(minimax_login::DevicePoll::Done(auth)) => {
            // 自检：用刚换到的令牌查一次今日签到状态，确认凭据真的能签。
            let status = Api::new(Site::Minimax, client.clone(), &auth.token)
                .status()
                .await;
            if !matches!(status, State::Ready | State::Signed) {
                MinimaxLoginPoll::Failed {
                    reason: format!("MiniMax 授权校验未通过：{}", status.detail()),
                }
            } else {
                match serde_json::to_string(&auth) {
                    Ok(packed) => {
                        let login = if auth.login.is_empty() {
                            "MiniMax 账号".to_string()
                        } else {
                            auth.login.clone()
                        };
                        let expires_at = auth.expires_at;
                        let mut slot = lock();
                        if let Some(cur) = slot.as_mut().filter(|s| s.state == state) {
                            cur.phase = Phase::Ready {
                                packed,
                                login: login.clone(),
                                expires_at,
                            };
                        }
                        return Ok(MinimaxLoginPoll::Ready { login, expires_at });
                    }
                    Err(_) => MinimaxLoginPoll::Failed {
                        reason: "凭据格式错误".into(),
                    },
                }
            }
        }
        Err(e) => MinimaxLoginPoll::Failed {
            reason: format!("{e:#}"),
        },
    };
    let reason = match &poll {
        MinimaxLoginPoll::Failed { reason } => reason.clone(),
        _ => String::new(),
    };
    {
        let mut slot = lock();
        if let Some(cur) = slot.as_mut().filter(|s| s.state == state) {
            cur.phase = Phase::Failed(reason);
        }
    }
    Ok(poll)
}

/// 把授权结果写进目标任务（新建任务或更新已有授权）。
#[tauri::command]
pub async fn commit_minimax_login(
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
            Site::Minimax,
            &alias,
            target.as_deref(),
            &packed,
            plan.as_ref(),
        )
    })
    .await
    .map_err(|_| "保存失败".to_string())??;
    // 落盘成功才清暂存：失败时用户可以直接重试，不用重新授权。
    let mut slot = lock();
    if slot.as_ref().is_some_and(|s| s.state == state) {
        *slot = None;
    }
    Ok(id)
}

/// 取消授权会话。
#[tauri::command]
pub fn cancel_minimax_login() -> Result<(), String> {
    *lock() = None;
    Ok(())
}

/// MiniMax 授权页只放行账号域的 https 地址，避免前端传入的任意串被当成外链打开。
fn allowed_auth_url(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    parsed.scheme() == "https"
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.port().is_none()
        && parsed.host_str() == Some("account.minimax.cn")
}

/// 在系统浏览器打开 MiniMax 官方授权页。
///
/// 授权地址由 [`start_minimax_login`] 从官方响应取得，这里再校验一次。
#[tauri::command]
pub fn open_minimax_url(url: String) -> Result<(), String> {
    if !allowed_auth_url(&url) {
        return Err("授权地址不合法".into());
    }
    tauri_plugin_opener::open_url(url, None::<&str>)
        .map_err(|_| "无法打开浏览器，请手动访问上面的地址".to_string())
}

#[cfg(test)]
mod tests {
    use super::allowed_auth_url;

    #[test]
    fn only_official_account_origin_is_opened() {
        assert!(allowed_auth_url(
            "https://account.minimax.cn/oauth2/device/verify?user_code=ABCD12"
        ));
        for bad in [
            "http://account.minimax.cn/oauth2/device/verify",
            "https://account.minimax.cn.evil.example/oauth2",
            "https://evil.example/account.minimax.cn",
            "https://user@account.minimax.cn/oauth2",
            "https://account.minimax.cn:8443/oauth2",
            "https://agent.minimax.cn/oauth2/device/verify",
            "javascript:alert(1)",
            "not a url",
        ] {
            assert!(!allowed_auth_url(bad), "必须拒绝: {bad}");
        }
    }
}
