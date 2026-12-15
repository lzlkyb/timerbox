use super::*;
use crate::commands::TaskCreatePlan;
use checkin::registry::{Candidate, candidate};

#[tauri::command]
pub fn add_manual_checkin(
    app: AppHandle,
    site: String,
    plan: Option<TaskCreatePlan>,
) -> Result<String, String> {
    let id = create(&app.state(), &site, plan.as_ref())?;
    refresh_tray_title(&app);
    Ok(id)
}

fn create(state: &AppState, site: &str, plan: Option<&TaskCreatePlan>) -> Result<String, String> {
    let target = candidate(site).ok_or("未知签到目标")?;
    let mut current = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = current.clone();
    if cfg.tasks.iter().any(
        |t| matches!(&t.spec, TaskSpec::ManualCheckin { site: existing, .. } if existing == site),
    ) {
        return Err("已有该提醒，请在原任务中调整时间".into());
    }
    // 不复用旧任务 id，避免迟到的确认落到另一条提醒上。
    let id = format!("manual-{}-{}", site, uuid::Uuid::new_v4());
    let mut task = TaskConfig {
        id: id.clone(),
        name: format!("{} 签到提醒", target.label),
        enabled: true,
        cloud: false,
        schedule: config::Schedule {
            jitter_mins: 0,
            ..config::Schedule::default_checkin()
        },
        spec: TaskSpec::ManualCheckin {
            site: site.into(),
            confirmed_day: None,
        },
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

pub(super) fn manual_result(
    task: &TaskConfig,
    trigger: &str,
    target: &Candidate,
    day: String,
    outcome: CheckinOutcome,
) -> RunOutcome {
    to_outcome(
        task,
        trigger,
        CheckinResult {
            site: target.label.clone(),
            template_id: target.id.clone(),
            template_version: 1,
            adapter_version: "manual-v1".into(),
            login_method: "手动".into(),
            account: "本机".into(),
            business_day: day,
            outcome,
            elapsed_ms: 0,
            balance: Default::default(),
            retry_after: None,
        },
        None,
    )
}

pub(super) fn reminder(target: &Candidate, confirmed: Option<&str>, day: &str) -> CheckinOutcome {
    if confirmed == Some(day) {
        CheckinOutcome::Skipped {
            reason: "今天已手动确认，不再提醒".into(),
        }
    } else {
        CheckinOutcome::UserActionRequired {
            detail: format!("请在 {} 签到后回到任务卡确认", target.label),
        }
    }
}

fn confirm(state: &AppState, id: &str, day: &str) -> Result<(TaskConfig, RunOutcome), String> {
    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let mut next = cfg.clone();
    let task = next
        .tasks
        .iter_mut()
        .find(|t| t.id == id && t.enabled && !t.cloud)
        .ok_or("提醒不存在或已暂停")?;
    let TaskSpec::ManualCheckin {
        site,
        confirmed_day,
    } = &mut task.spec
    else {
        return Err("仅签到提醒可手动确认".into());
    };
    let target = candidate(site).ok_or("未知签到目标")?;
    if confirmed_day.as_deref() == Some(day) {
        return Err("今天已经确认过了".into());
    }
    *confirmed_day = Some(day.into());
    let task = task.clone();
    config::save(&state.data_dir, &next).map_err(|e| e.to_string())?;
    *cfg = next;
    let run = manual_result(
        &task,
        "人工确认",
        target,
        day.into(),
        CheckinOutcome::UserConfirmed {
            detail: "本人确认已完成，未核验站点回执或额度".into(),
        },
    );
    Ok((task, run))
}

#[tauri::command]
pub async fn confirm_manual_checkin(
    app: AppHandle,
    task_id: String,
    day: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _guard = state.run_lock.lock().unwrap_or_else(|e| e.into_inner());
        if day != chrono::Local::now().date_naive().to_string() {
            return Err("日期已切换，请重新核对今天的签到".into());
        }
        let (task, run) = confirm(&state, &task_id, &day)?;
        finish(&app, &state, &task, "人工确认", run);
        Ok(())
    })
    .await
    .map_err(|_| "无法记录确认")?
}

// 只在用户主动点击时交给系统打开固定应用入口。调度线程永远不启动应用或获取焦点。
#[tauri::command]
pub fn open_workbuddy() -> Result<(), String> {
    #[cfg(windows)]
    let paths: Vec<_> = ["APPDATA", "PROGRAMDATA"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|p| {
            std::path::PathBuf::from(p).join(r"Microsoft\Windows\Start Menu\Programs\WorkBuddy.lnk")
        })
        .collect();
    #[cfg(target_os = "macos")]
    let paths = vec![std::path::PathBuf::from("/Applications/WorkBuddy.app")];
    #[cfg(not(any(windows, target_os = "macos")))]
    let paths: Vec<std::path::PathBuf> = Vec::new();
    let path = paths
        .into_iter()
        .find(|p| p.exists())
        .ok_or("找不到 WorkBuddy，请确认已安装或自行打开客户端")?;
    tauri_plugin_opener::open_path(path.to_string_lossy().to_string(), None::<&str>)
        .map_err(|_| "无法打开 WorkBuddy，请自行启动客户端".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_state::is_schedulable;

    #[test]
    fn reminders_cannot_be_promoted_to_custom_sites() {
        for site in checkin::registry::candidates() {
            let mut tpl = checkin::template::test_registry::api_checkin_site("/api/user/checkin");
            tpl.alt_origins.push(site.origin.clone());
            assert!(tpl.clone().customized().unwrap_err().contains("签到提醒"));
            tpl.alt_origins.clear();
            tpl.origin = site.origin.clone();
            assert!(tpl.customized().unwrap_err().contains("签到提醒"));
        }
    }

    #[test]
    fn local_only_targets_need_no_accounts() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let state = AppState::new(dir.clone(), AppConfig::default());
        assert!(create(&state, "unknown", None).is_err());
        for site in [
            "workbuddy",
            "xingchi",
            "toter",
            "jianzhile",
            "seekai",
            "wong",
        ] {
            let id = create(&state, site, None).unwrap();
            assert!(create(&state, site, None).is_err());
            let mut cfg = config::load(&dir);
            let task = cfg.tasks.iter().find(|t| t.id == id).unwrap();
            assert!(is_schedulable(&cfg, task));
            assert_eq!(task.schedule.times, ["09:00"]);
            assert_eq!(task.schedule.jitter_mins, 0);
            assert!(cfg.cloud_blocker(task).is_some());
            cfg.tasks.iter_mut().find(|t| t.id == id).unwrap().cloud = true;
            assert!(config::sanitize(&mut cfg).is_err());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn confirmation_survives_restart_and_only_suppresses_one_day() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let state = AppState::new(dir.clone(), AppConfig::default());
        let id = create(&state, "workbuddy", None).unwrap();
        let today = "2026-12-14";
        assert!(confirm(&state, "zepp-step", today).is_err());
        let (_, result) = confirm(&state, &id, today).unwrap();
        assert_eq!((result.last.success, result.last.failed), (0, 0));
        assert!(matches!(
            result.last.checkin.unwrap().outcome,
            CheckinOutcome::UserConfirmed { .. }
        ));
        let cfg = config::load(&dir);
        let task = cfg.tasks.iter().find(|t| t.id == id).unwrap();
        let TaskSpec::ManualCheckin {
            site,
            confirmed_day,
        } = &task.spec
        else {
            panic!()
        };
        let target = candidate(site).unwrap();
        assert!(matches!(
            reminder(target, confirmed_day.as_deref(), today),
            CheckinOutcome::Skipped { .. }
        ));
        let next = reminder(target, confirmed_day.as_deref(), "2026-12-15");
        assert!(matches!(next, CheckinOutcome::UserActionRequired { .. }));
        assert!(!next.is_success() && !next.is_failure());
        let restart = AppState::new(dir.clone(), cfg);
        assert!(confirm(&restart, &id, today).is_err());
        assert!(confirm(&restart, &id, "2026-12-15").is_ok());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
