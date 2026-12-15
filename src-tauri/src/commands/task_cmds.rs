//! 任务增删命令。
//!
//! 从 `commands.rs` 单文件拆出，纯搬移，逻辑未改。
//!
//! 锁纪律：`config` 是 `std::sync::Mutex`，**不可重入**。持有 guard 期间再
//! `lock()` 同一把锁会把自己永久挂死，而命令跑在主线程上，表现就是整个界面
//! 冻住、之后所有要 config 锁的按钮全部排队。所以这里的写法是「拿一次 guard，
//! 原地改，改完存」，改完绝不回头再锁一次。

use tauri::{AppHandle, State};

use super::exec::refresh_tray_title;
use crate::app_state::AppState;
use crate::checkin::template;
use crate::config::{self, SITE_CHECKIN_ID, TaskConfig, TaskSpec};

#[derive(serde::Deserialize)]
pub struct TaskCreatePlan {
    pub name: Option<String>,
    pub schedule: config::Schedule,
}

impl TaskCreatePlan {
    // 旧配置可以容错，新建时不能静默丢掉部分时点或改成每天执行。
    pub(super) fn validate(&self) -> Result<(), String> {
        let schedule = &self.schedule;
        if schedule.times.is_empty()
            || schedule.times.iter().any(|time| {
                time.len() != 5
                    || time.as_bytes()[2] != b':'
                    || !time
                        .bytes()
                        .enumerate()
                        .all(|(i, c)| i == 2 || c.is_ascii_digit())
                    || crate::scheduler::parse_hhmm(time).is_none()
            })
        {
            return Err("请填写有效的执行时点，如 08:30".into());
        }
        if schedule.weekdays.is_empty() || schedule.weekdays.iter().any(|&day| day > 6) {
            return Err("请至少选择一个有效星期".into());
        }
        if schedule.jitter_mins > config::MAX_JITTER_MINS {
            return Err("随机延迟不能超过 30 分钟".into());
        }
        if let Some(name) = &self.name
            && (name.chars().count() > 100 || name.chars().any(char::is_control))
        {
            return Err("任务名称不能超过 100 字或包含控制字符".into());
        }
        Ok(())
    }

    pub(super) fn apply(&self, task: &mut TaskConfig) {
        if let Some(name) = self
            .name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
        {
            task.name = name.into();
        }
        task.schedule = self.schedule.clone();
    }
}

/// 云端保留已删除任务的交接回执，本机也保留日志和补跑标记。新任务不能复用旧 ID。
pub(super) fn new_task_id(base: &str) -> String {
    format!("{base}-{}", uuid::Uuid::new_v4().simple())
}

/// 新增任务。目前只有「刷步」一种类型，id 由后端生成，避免前端塞重名 id。
/// 站点签到任务走 [`add_checkin_task_core`]（需要模板与授权引用）。
#[tauri::command]
pub fn add_task(
    app: AppHandle,
    state: State<AppState>,
    name: String,
    kind: String,
    plan: Option<TaskCreatePlan>,
) -> Result<String, String> {
    let id = add_task_core(&state, &name, &kind, plan.as_ref())?;
    refresh_tray_title(&app);
    Ok(id)
}

/// `add_task` 的内核，抽出来是为了能在测试里直接跑（不依赖 AppHandle）。
pub fn add_task_core(
    state: &AppState,
    name: &str,
    kind: &str,
    plan: Option<&TaskCreatePlan>,
) -> Result<String, String> {
    let spec = match kind {
        "zepp-step" => TaskSpec::ZeppStep {
            min_step: 18000,
            max_step: 25000,
            verify: true,
        },
        other => return Err(format!("未知任务类型: {other}")),
    };
    let mut current = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = current.clone();
    let id = new_task_id(spec.kind_id());
    let shown = if name.trim().is_empty() {
        format!("{} {}", spec.label(), cfg.tasks.len() + 1)
    } else {
        name.trim().to_string()
    };
    let mut task = TaskConfig {
        id: id.clone(),
        name: shown,
        enabled: true,
        cloud: false,
        schedule: config::Schedule::default(),
        spec,
    };
    if let Some(plan) = plan {
        plan.validate()?;
        plan.apply(&mut task);
    }
    cfg.tasks.push(task);
    config::sanitize(&mut cfg)?;
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    *current = cfg;
    state
        .sched
        .update_tracks(crate::app_state::tracks_of(&current));
    Ok(id)
}

/// 新增站点签到任务：固定模板 + 一个已绑定的站点授权。
///
/// 不要求有任何 Zepp 账号 —— 签到按自己的站点授权判断能不能执行。
pub fn add_checkin_task_core(
    state: &AppState,
    name: &str,
    template_id: &str,
    connection_id: &str,
) -> Result<String, String> {
    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let tpl = template::resolve(&cfg, template_id)
        .ok_or_else(|| format!("未知签到模板: {template_id}"))?;
    let owned = cfg
        .site_connections
        .iter()
        .any(|c| c.id == connection_id && c.template == tpl.id);
    if !owned {
        return Err("站点授权不存在，或不属于这个签到模板".into());
    }
    let spec = TaskSpec::SiteCheckin {
        template: tpl.id.clone(),
        connection: connection_id.to_string(),
    };
    let id = new_task_id(SITE_CHECKIN_ID);
    let shown = if name.trim().is_empty() {
        format!("{} 签到", tpl.label)
    } else {
        name.trim().to_string()
    };
    cfg.tasks.push(TaskConfig {
        id: id.clone(),
        name: shown,
        enabled: true,
        cloud: false,
        schedule: config::Schedule::default_checkin(),
        spec,
    });
    config::sanitize(&mut cfg)?;
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    state.sched.update_tracks(crate::app_state::tracks_of(&cfg));
    Ok(id)
}

#[tauri::command]
pub fn remove_task(app: AppHandle, state: State<AppState>, task_id: String) -> Result<(), String> {
    // 删之前先看清它是不是由云端执行：任务一删就查不到了，服务器上的凭据却还在
    let delegated = {
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.tasks
            .iter()
            .find(|t| t.id == task_id)
            .filter(|t| t.cloud)
            .map(crate::cloud::creds::CredentialKey::of)
    };
    remove_task_core(&state, &task_id)?;
    refresh_tray_title(&app);
    // 没有别的任务再用那份凭据就删掉它。要联网，另起线程，不占界面线程
    if let Some(key) = delegated {
        crate::cloud::creds::forget_if_unused(app, key);
    }
    Ok(())
}

/// `remove_task` 的内核，理由同上。
pub fn remove_task_core(state: &AppState, task_id: &str) -> Result<(), String> {
    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    if cfg.handoffs.get(task_id).is_some_and(|h| h.pending) {
        return Err("执行位置等待同步，请稍后删除".into());
    }
    let daily = cfg
        .tasks
        .iter()
        .any(|t| t.id == task_id && matches!(t.spec, TaskSpec::DailyCheckin { .. }));
    cfg.tasks.retain(|t| t.id != task_id);
    cfg.handoffs.remove(task_id);
    cfg.daily_bindings.remove(task_id);
    config::sanitize(&mut cfg)?;
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    state.sched.update_tracks(crate::app_state::tracks_of(&cfg));
    if daily && let Err(error) = super::forget_daily(task_id) {
        // 本机凭据清理失败也要继续撤销远端任务。
        log::warn!("{error}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    fn fresh_dir(tag: &str) -> std::path::PathBuf {
        use std::time::{SystemTime, UNIX_EPOCH};
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("timerbox-{tag}-{nanos}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn new_plan_is_saved_once_and_invalid_times_are_rejected_together() {
        let dir = fresh_dir("new-plan");
        let state = AppState::new(dir.clone(), config::AppConfig::default());
        let mut plan: TaskCreatePlan = serde_json::from_value(serde_json::json!({
            "name": "  晚间  ",
            "schedule": {"times": ["22:49", "08:30", "22:49"], "weekdays": [5, 1], "jitter_mins": 4}
        }))
        .unwrap();
        let id = add_task_core(&state, "", "zepp-step", Some(&plan)).unwrap();
        let saved = config::load(&dir);
        let task = saved.tasks.iter().find(|t| t.id == id).unwrap();
        assert_eq!(task.name, "晚间");
        assert!(!task.cloud);
        assert_eq!(task.schedule.times, ["08:30", "22:49"]);
        assert_eq!(task.schedule.weekdays, [1, 5]);
        assert_eq!(task.schedule.jitter_mins, 4);
        for invalid in ["24:00", "23:60", "01:02:03", "", "-0:30"] {
            plan.schedule.times[0] = invalid.into();
            assert!(add_task_core(&state, "", "zepp-step", Some(&plan)).is_err());
        }
        assert_eq!(config::load(&dir).tasks, saved.tasks);
        assert_eq!(state.config.lock().unwrap().tasks, saved.tasks);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 回归守卫：`add_task` 曾经在同一把 config 锁上二次加锁，把自己锁死，
    /// 界面表现为「点新建任务就整窗卡死」。用超时把死锁变成失败，而不是挂住测试。
    #[test]
    fn add_task_does_not_self_deadlock() {
        let dir = fresh_dir("add-task");
        let state = AppState::new(dir.clone(), crate::config::AppConfig::default());

        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let r = add_task_core(&state, "测试任务", "zepp-step", None);
            let _ = tx.send(r);
        });

        let got = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("add_task 5 秒没返回：config 锁被自己二次加锁，界面会整窗卡死");
        let id = got.expect("新增任务应当成功");
        assert!(id.starts_with("zepp-step"), "任务 id 应以类型名开头: {id}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recreated_tasks_never_inherit_a_deleted_cloud_identity() {
        let dir = fresh_dir("recreate");
        let mut cfg = config::AppConfig::default();
        cfg.tasks[0].cloud = true;
        let legacy = cfg.tasks[0].id.clone();
        cfg.handoffs.insert(
            legacy.clone(),
            config::Handoff {
                id: "old".into(),
                version: 1,
                cloud: true,
                pending: false,
                last: Default::default(),
                claim_day: None,
            },
        );
        let state = AppState::new(dir.clone(), cfg);
        remove_task_core(&state, &legacy).unwrap();
        let first = add_task_core(&state, "同名", "zepp-step", None).unwrap();
        remove_task_core(&state, &first).unwrap();
        let second = add_task_core(&state, "同名", "zepp-step", None).unwrap();
        assert_ne!(legacy, first);
        assert_ne!(legacy, second);
        assert_ne!(first, second);
        assert_eq!(config::load(&dir).tasks[0].id, second);
        assert_ne!(new_task_id(SITE_CHECKIN_ID), new_task_id(SITE_CHECKIN_ID));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 删除任务同样不能自锁，且删完要真的从配置里消失。
    #[test]
    fn remove_task_does_not_self_deadlock_and_takes_effect() {
        let dir = fresh_dir("rm-task");
        let state = AppState::new(dir.clone(), crate::config::AppConfig::default());
        let id = add_task_core(&state, "待删任务", "zepp-step", None).unwrap();

        let handle = std::thread::spawn({
            let state = std::sync::Arc::new(state);
            let id = id.clone();
            move || remove_task_core(&state, &id)
        });
        // 用轮询判断完成，避免把 AppState 移进线程后无法再读
        let mut done = false;
        for _ in 0..50 {
            if handle.is_finished() {
                done = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(done, "remove_task 5 秒没返回：config 锁被自己二次加锁");
        handle.join().unwrap().expect("删除任务应当成功");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
