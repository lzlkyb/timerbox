//! AI 管家（盒仔玥玥）的界面命令：设置与密钥、连接测试、会话。
//!
//! 全部是薄封装，逻辑在 `crate::agent`，全部放进阻塞线程池，理由和 `get_status` 一样：
//! 不能让命令线程等着，否则整个窗口的按钮都在排队。设置页的四个命令也不例外——它们
//! 每一个都要读或写系统凭据库，而同步命令跑在主线程上，凭据库一卡窗口就点不动。
//! 界面那边 `invoke` 本来就是异步的，命令改不改都一样调用。

use tauri::{AppHandle, Emitter, Manager};

use super::exec::refresh_tray_title;
use crate::agent::{
    AgentPlan, AgentProgress, AgentState, AgentTurn, Outcome, TaskPlanArgs, runtime, settings,
};
use crate::app_state::AppState;

/// 一轮对话进行到哪一步。界面据此把「正在理解」换成「正在读本机」，
/// 不用等整轮结束才更新。
pub const AGENT_PROGRESS_EVENT: &str = "agent-progress";

#[tauri::command]
pub async fn agent_get_settings(app: AppHandle) -> Result<settings::AiSettingsView, String> {
    tauri::async_runtime::spawn_blocking(move || {
        // 先把设置抄出来再读凭据库、再问云端：不在拿着配置锁的时候等系统
        let current = app
            .state::<AppState>()
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ai
            .clone();
        settings::view(
            &app.state::<AppState>(),
            &app.state::<AgentState>(),
            &current,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn agent_update_settings(
    app: AppHandle,
    patch: settings::AiSettingsPatch,
) -> Result<settings::AiSettingsView, String> {
    tauri::async_runtime::spawn_blocking(move || {
        settings::update_core(&app.state::<AppState>(), &app.state::<AgentState>(), patch)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn agent_set_api_key(
    app: AppHandle,
    key: String,
) -> Result<settings::AiSettingsView, String> {
    tauri::async_runtime::spawn_blocking(move || {
        settings::set_api_key_core(&app.state::<AppState>(), &app.state::<AgentState>(), &key)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn agent_clear_api_key(app: AppHandle) -> Result<settings::AiSettingsView, String> {
    tauri::async_runtime::spawn_blocking(move || {
        settings::clear_api_key_core(&app.state::<AppState>(), &app.state::<AgentState>())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn agent_test_connection(app: AppHandle) -> Result<settings::AiTestResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        settings::test_core(&app.state::<AppState>(), &app.state::<AgentState>())
    })
    .await
    .map_err(|e| e.to_string())
}

#[derive(Clone, serde::Serialize)]
struct RequestProgress<'a> {
    #[serde(rename = "requestId")]
    request_id: Option<&'a str>,
    #[serde(flatten)]
    step: AgentProgress,
}

#[tauri::command]
pub async fn agent_send(
    app: AppHandle,
    session_id: String,
    text: String,
    page: Option<String>,
    selection: Option<runtime::Selection>,
    request_id: Option<String>,
) -> Result<AgentTurn, String> {
    let emitter = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let progress = move |step: AgentProgress| {
            // 界面没开或已经关了，发不出去也不影响这一轮
            let _ = emitter.emit(
                AGENT_PROGRESS_EVENT,
                RequestProgress {
                    request_id: request_id.as_deref(),
                    step,
                },
            );
        };
        runtime::send_with(
            &state,
            &app.state::<AgentState>(),
            &session_id,
            &text,
            page.as_deref().unwrap_or("plan"),
            selection,
            &progress,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 用户按了「停」：这一轮在下一个检查点收手，已经读到的内容保留。
#[tauri::command]
pub async fn agent_stop(app: AppHandle, session_id: String) -> Result<(), String> {
    app.state::<AgentState>().request_stop(&session_id);
    Ok(())
}

/// 用户在计划卡上改了字段：重新校验并更新计划。不产生任何副作用。
#[tauri::command]
pub async fn agent_preview(
    app: AppHandle,
    plan_id: String,
    args: TaskPlanArgs,
) -> Result<AgentPlan, String> {
    tauri::async_runtime::spawn_blocking(move || {
        runtime::preview(
            &app.state::<AppState>(),
            &app.state::<AgentState>(),
            &plan_id,
            args,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn agent_confirm(app: AppHandle, plan_id: String) -> Result<AgentTurn, String> {
    let runner = app.clone();
    let turn = tauri::async_runtime::spawn_blocking(move || {
        let state = runner.state::<AppState>();
        runtime::confirm_with_app(
            &state,
            &runner.state::<AgentState>(),
            &plan_id,
            &|task_id| {
                // 与手动「立即执行」同一个入口：照常做最小间隔、执行锁和运行日志；
                // 被主动跳过时把原因带回去，管家如实说明「这次没有运行」
                super::exec::trigger_task_outcome(&runner, task_id, "手动", None, false).skip_reason
            },
            &runner,
            &|step| {
                let _ = runner.emit(
                    AGENT_PROGRESS_EVENT,
                    RequestProgress {
                        request_id: Some(&plan_id),
                        step,
                    },
                );
            },
        )
    })
    .await
    .map_err(|e| e.to_string())??;
    // 任务表变了（成功，或写入后需要核对），托盘上的下次执行要跟着更新
    if turn.outcome != Outcome::Failed {
        refresh_tray_title(&app);
    }
    Ok(turn)
}

#[tauri::command]
pub async fn agent_cancel(app: AppHandle, plan_id: String) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        runtime::cancel(
            &app.state::<AppState>(),
            &app.state::<AgentState>(),
            &plan_id,
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 只读查看最近的本机 AI 操作摘要；参数、密钥和凭据不会出现在返回值里。
#[tauri::command]
pub async fn agent_audit_list(
    app: AppHandle,
    limit: Option<usize>,
) -> Result<Vec<crate::agent::audit::AuditEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::agent::audit::list(&app.state::<AppState>().data_dir, limit.unwrap_or(20))
    })
    .await
    .map_err(|e| e.to_string())
}
