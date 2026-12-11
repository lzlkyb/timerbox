//! 任务增删命令。
//!
//! 从 `commands.rs` 单文件拆出，纯搬移，逻辑未改。

use tauri::{AppHandle, State};

use super::exec::refresh_tray_title;
use crate::app_state::AppState;
use crate::config::{self, TaskConfig, TaskSpec};

/// 新增任务。目前只有「刷步」一种类型，id 由后端生成，避免前端塞重名 id。
#[tauri::command]
pub fn add_task(
    app: AppHandle,
    state: State<AppState>,
    name: String,
    kind: String,
) -> Result<String, String> {
    let spec = match kind.as_str() {
        "zepp-step" => TaskSpec::ZeppStep {
            min_step: 18000,
            max_step: 25000,
            verify: true,
        },
        other => return Err(format!("未知任务类型: {other}")),
    };
    let mut cfg = state.config.lock().map_err(|e| e.to_string())?;
    // id 用「类型-序号」，与 marker 的 v1 兼容路径（zepp-step）不冲突：
    // 第一个刷步任务沿用 zepp-step，再加的用 zepp-step-2
    let base = spec.kind_id().to_string();
    let id = if !cfg.tasks.iter().any(|t| t.id == base) {
        base
    } else {
        let mut n = 2;
        loop {
            let cand = format!("{base}-{n}");
            if !cfg.tasks.iter().any(|t| t.id == cand) {
                break cand;
            }
            n += 1;
        }
    };
    let shown = if name.trim().is_empty() {
        format!("{} {}", spec.label(), cfg.tasks.len() + 1)
    } else {
        name.trim().to_string()
    };
    cfg.tasks.push(TaskConfig {
        id: id.clone(),
        name: shown,
        enabled: true,
        schedule: config::Schedule::default(),
        spec,
    });
    config::sanitize(&mut cfg)?;
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    if let Ok(mut c) = state.config.lock() {
        *c = cfg.clone();
    }
    state.sched.update_tracks(crate::app_state::tracks_of(&cfg));
    refresh_tray_title(&app);
    Ok(id)
}

#[tauri::command]
pub fn remove_task(app: AppHandle, state: State<AppState>, task_id: String) -> Result<(), String> {
    let mut cfg = state.config.lock().map_err(|e| e.to_string())?;
    cfg.tasks.retain(|t| t.id != task_id);
    config::sanitize(&mut cfg)?;
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    if let Ok(mut c) = state.config.lock() {
        *c = cfg.clone();
    }
    state.sched.update_tracks(crate::app_state::tracks_of(&cfg));
    refresh_tray_title(&app);
    Ok(())
}
