//! 站点签到的命令：模板列表、账号绑定与解绑、创建签到任务。
//!
//! 绑定是唯一会让用户在浏览器窗口里操作的流程，所以这里只负责「校验参数、
//! 起线程、推事件」；真正的等待逻辑在 `checkin::bind`，它不依赖 Tauri。
//!
//! 绑定放在后台线程里做：它要等用户最多十分钟，不能占着命令线程。

use super::exec::{refresh_tray_title, try_acquire};
use crate::app_state::{AppState, BindProgress};
use crate::checkin::bind::{BindOptions, BindSuccess, bind};
use crate::checkin::browser;
use crate::checkin::registry::{self, SiteTemplateView};
use crate::checkin::result::{CheckinOutcome, CheckinResult};
use crate::checkin::template::{self, ADAPTER_VERSION, SiteTemplate};
use crate::config::{self, AUTH_OK, TaskSpec};
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

mod bind;
mod connection;

pub use bind::*;
pub use connection::*;

/// Agent 签到草稿复用同一保存内核；这里只转发无 AppHandle 的调用。
pub(crate) fn add_checkin_task_with_schedule_core(
    state: &AppState,
    name: &str,
    template_id: &str,
    connection_id: &str,
    schedule: crate::config::Schedule,
    expected_template_version: Option<u32>,
) -> Result<String, String> {
    super::task_cmds::add_checkin_task_with_schedule_core(
        state,
        name,
        template_id,
        connection_id,
        schedule,
        expected_template_version,
    )
}

/// 只读探测一个网址：认出它是什么程序、能怎么签到，并给出站点模板草稿。
///
/// 探测只发不带凭据的 GET（见 `checkin::probe`）。要等网络，放进阻塞线程池，
/// 不占命令线程。
#[tauri::command]
pub async fn probe_site(url: String) -> Result<crate::checkin::probe::ProbeReport, String> {
    tauri::async_runtime::spawn_blocking(move || crate::checkin::probe::probe(&url))
        .await
        .map_err(|e| format!("探测站点失败: {e}"))?
}

/// 内置站点 + 用户添加的站点。后者在配置里，取用时已按内置目录规范化。
/// 每条带上健康度：声明值再叠上账本里的真实结果（已验证 / 待验证 / 可能已失效 / 已失效）。
#[tauri::command]
pub fn list_checkin_templates(state: State<AppState>) -> Vec<SiteTemplateView> {
    // 先读账本再取配置：账本是磁盘 IO，不要持着配置锁去做
    let ledger = crate::checkin::ledger::load(&state.data_dir);
    let today = chrono::Local::now()
        .date_naive()
        .format("%Y-%m-%d")
        .to_string();
    let views = {
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        registry::views(&cfg)
    };
    crate::checkin::health::apply(views, &ledger, &today)
}

#[tauri::command]
pub async fn preview_checkin(app: AppHandle, task_id: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        use crate::checkin::{acceptance, adapter};
        let state = app.state::<AppState>();
        let cfg = state
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let task = cfg
            .tasks
            .iter()
            .find(|t| t.id == task_id && !t.cloud)
            .ok_or("请选择本机站点任务")?;
        let (template, connection) = task.spec.checkin_ref().ok_or("请选择站点签到任务")?;
        if !acceptance::eligible(&cfg, task, true) {
            return Err("请先绑定有效的站点账号".into());
        }
        let tpl = template::resolve(&cfg, template).ok_or("找不到签到模板")?;
        let conn = cfg
            .site_connections
            .iter()
            .find(|c| c.id == connection)
            .ok_or("请先绑定站点账号")?;
        let lock = state.profile_lock(connection);
        let _lease = lock
            .try_lock()
            .map_err(|_| "该站点会话正在使用，请稍后再试")?;
        let input = adapter::RunInput {
            tpl: &tpl,
            conn,
            profile_dir: browser::profile_dir(&state.data_dir, connection),
            headless: true,
            button_timeout: None,
        };
        adapter::preview(&input)
    })
    .await
    .map_err(|_| "查询站点状态失败")?
}

/// 保存一个用户添加的站点（由探测生成、用户确认）。保存前按内置目录规范化：
/// 提供方规则只认目录里的，导航白名单由入口与目录推出来。
///
/// 同一个站点重复添加就是更新它：引用它的授权与任务不受影响。
#[tauri::command]
pub fn add_checkin_site(
    app: AppHandle,
    state: State<AppState>,
    template: SiteTemplate,
) -> Result<(), String> {
    let site = template
        .customized()
        .map_err(|e| format!("这个站点不能用: {e}"))?;
    let (id, label) = (site.id.clone(), site.label.clone());
    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let known = cfg.site_templates.iter().any(|t| t.id == id);
    cfg.site_templates.retain(|t| t.id != id);
    cfg.site_templates.push(site);
    config::sanitize(&mut cfg)?;
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    state.sched.update_tracks(crate::app_state::tracks_of(&cfg));
    drop(cfg);
    log::info!(
        "{}用户站点 {label}（{id}）",
        if known { "更新" } else { "添加" }
    );
    refresh_tray_title(&app);
    Ok(())
}

/// 删掉一个用户添加的站点。还有授权或任务在用它时拒绝：它们离了模板跑不了，
/// 留着只会在界面上变成一堆「找不到签到模板」。
#[tauri::command]
pub fn remove_checkin_site(
    app: AppHandle,
    state: State<AppState>,
    id: String,
) -> Result<(), String> {
    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    if !cfg.site_templates.iter().any(|t| t.id == id) {
        return Ok(());
    }
    if cfg.site_connections.iter().any(|c| c.template == id) {
        return Err("还有站点授权在用这个站点，请先解除那些授权".into());
    }
    if cfg
        .tasks
        .iter()
        .any(|t| t.spec.checkin_ref().is_some_and(|(tp, _)| tp == id))
    {
        return Err("还有签到任务在用这个站点，请先删除那些任务".into());
    }
    cfg.site_templates.retain(|t| t.id != id);
    config::sanitize(&mut cfg)?;
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    state.sched.update_tracks(crate::app_state::tracks_of(&cfg));
    drop(cfg);
    log::info!("删除用户站点 {id}");
    refresh_tray_title(&app);
    Ok(())
}

#[tauri::command]
pub fn add_checkin_task(
    app: AppHandle,
    state: State<AppState>,
    name: String,
    template: String,
    connection: String,
) -> Result<String, String> {
    let id = super::task_cmds::add_checkin_task_core(&state, &name, &template, &connection)?;
    refresh_tray_title(&app);
    Ok(id)
}

/// 解除站点授权：删掉授权记录与它的浏览器配置目录（里面的会话一并消失）。
/// 引用它的任务保留，**开关也不动**：之后显示「待授权」，重新绑定即可恢复。
///
/// 放到阻塞线程池：等会话锁、删目录都可能要几秒，同步命令跑在主线程上会把界面冻住。
#[tauri::command]
pub async fn unbind_site_account(app: AppHandle, connection: String) -> Result<(), String> {
    let done = tauri::async_runtime::spawn_blocking({
        let app = app.clone();
        let connection = connection.clone();
        move || unbind_core(&app, &connection)
    })
    .await;
    match done {
        Ok(Ok(())) => {
            refresh_tray_title(&app);
            Ok(())
        }
        Ok(Err(e)) => Err(e),
        Err(e) => Err(format!("解除授权失败: {e}")),
    }
}

#[cfg(test)]
mod tests;
