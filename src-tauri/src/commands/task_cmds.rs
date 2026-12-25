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
use crate::config::{self, SITE_CHECKIN_ID, TaskConfig, TaskSpec, ZEPP_STEP_ID};

#[derive(serde::Deserialize)]
pub struct TaskCreatePlan {
    #[serde(default)]
    pub start_paused: bool,
    pub name: Option<String>,
    pub schedule: config::Schedule,
}

#[derive(serde::Deserialize)]
pub struct ZeppTaskPlan {
    #[serde(default)]
    pub start_paused: bool,
    pub schedule: config::Schedule,
    pub account_ids: Vec<String>,
    /// 批量建刷步任务时一次性带上的步数设置；不传走默认（区间 18000–25000）。
    #[serde(default)]
    pub zepp: Option<config::StepSettings>,
}

/// 校验一份时间表：时点、星期、随机延迟。新建任务和 AI 管家的计划预览共用。
pub(crate) fn validate_schedule(schedule: &config::Schedule) -> Result<(), String> {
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
        return Err(format!("随机延迟不能超过 {} 分钟", config::MAX_JITTER_MINS));
    }
    Ok(())
}

/// 把每个时间点往后顺延 `minutes` 分钟；顺延后越过 23:59 的丢掉（当天不跨日）。
fn shift_times(times: &[String], minutes: u32) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in times {
        let Some(m) = crate::scheduler::parse_hhmm(t) else {
            continue;
        };
        let shifted = m + i64::from(minutes);
        if shifted < 1440 {
            out.push(format!("{:02}:{:02}", shifted / 60, shifted % 60));
        }
    }
    out.sort();
    out.dedup();
    if out.is_empty() { times.to_vec() } else { out }
}

pub(crate) fn validate_task_name(name: &str) -> Result<(), String> {
    if name.chars().count() > 100 || name.chars().any(char::is_control) {
        return Err("任务名称不能超过 100 字或包含控制字符".into());
    }
    Ok(())
}

/// 校验并解析要绑定的账号：去空、去重，必须存在、启用且有密码。返回 (id, 账号名)。
///
/// 新建任务和 AI 管家的计划预览共用：两边对「账号能不能用」的判断不能各说各话。
pub(crate) fn resolve_accounts(
    cfg: &config::AppConfig,
    account_ids: &[String],
) -> Result<Vec<(String, String)>, String> {
    let mut chosen: Vec<(String, String)> = Vec::new();
    for raw in account_ids {
        let id = raw.trim();
        if id.is_empty() {
            return Err("请选择要绑定的账号".into());
        }
        if chosen.iter().any(|(existing, _)| existing == id) {
            continue;
        }
        let Some(account) = cfg.accounts.iter().find(|a| a.id == id) else {
            return Err("选择的账号不存在，请刷新后重试".into());
        };
        if !account.enabled {
            return Err(format!(
                "账号 {} 已停用，请先启用或改选其他账号",
                config::mask_user(&account.user)
            ));
        }
        if account.password.is_empty() {
            return Err(format!(
                "账号 {} 缺少密码，请先补上密码",
                config::mask_user(&account.user)
            ));
        }
        chosen.push((id.to_string(), account.user.clone()));
    }
    if chosen.is_empty() {
        return Err("请至少选择一个账号".into());
    }
    Ok(chosen)
}

impl TaskCreatePlan {
    // 旧配置可以容错，新建时不能静默丢掉部分时点或改成每天执行。
    pub(super) fn validate(&self) -> Result<(), String> {
        validate_schedule(&self.schedule)?;
        if let Some(name) = &self.name {
            validate_task_name(name)?;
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
        if self.start_paused {
            task.enabled = false;
        }
    }
}

/// 云端保留已删除任务的交接回执，本机也保留日志和补跑标记。新任务不能复用旧 ID。
pub(super) fn new_task_id(base: &str) -> String {
    format!("{base}-{}", uuid::Uuid::new_v4().simple())
}

/// 新建刷步任务：界面上多选账号，保存时按账号拆成 N 条单账号任务。
///
/// 一条刷步任务只操作一个账号（本地与云端同一语义）。整批校验通过才一次性落盘，
/// 任一账号不存在或已停用就整批拒绝。
#[tauri::command]
pub fn add_zepp_tasks(
    app: AppHandle,
    state: State<AppState>,
    name: String,
    plan: ZeppTaskPlan,
) -> Result<Vec<String>, String> {
    let ids = add_zepp_tasks_core(&state, &name, &plan)?;
    refresh_tray_title(&app);
    Ok(ids)
}

pub fn add_zepp_tasks_core(
    state: &AppState,
    name: &str,
    plan: &ZeppTaskPlan,
) -> Result<Vec<String>, String> {
    let name = name.trim();
    validate_task_name(name)?;
    validate_schedule(&plan.schedule)?;
    let mut current = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let mut cfg = current.clone();
    let chosen = resolve_accounts(&cfg, &plan.account_ids)?;
    let base = if name.is_empty() { "刷步" } else { name };
    // 单选且用户自己起了名字：保留原名；多选或没起名：带上脱敏账号区分
    let keep_name = chosen.len() == 1 && !name.is_empty();
    let step_base = plan.zepp.clone().unwrap_or_default();
    let mut ids = Vec::new();
    for (index, (account_id, user)) in chosen.iter().enumerate() {
        let id = new_task_id(ZEPP_STEP_ID);
        let shown = if keep_name {
            base.to_string()
        } else {
            config::zepp_split_name(base, user)
        };
        // 多账号错峰：第 n 个账号的时间表顺延 n × stagger 分钟（不跨日）。
        let schedule = if index == 0 || step_base.stagger_mins == 0 {
            plan.schedule.clone()
        } else {
            let shift = u32::from(step_base.stagger_mins) * index as u32;
            config::Schedule {
                times: shift_times(&plan.schedule.times, shift),
                ..plan.schedule.clone()
            }
        };
        cfg.tasks.push(TaskConfig {
            id: id.clone(),
            name: shown,
            enabled: !plan.start_paused,
            cloud: false,
            schedule,
            spec: TaskSpec::ZeppStep {
                account_id: account_id.clone(),
                step: step_base.clone(),
            },
        });
        ids.push(id);
    }
    config::sanitize(&mut cfg)?;
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    state.sched.update_tracks(crate::app_state::tracks_of(&cfg));
    *current = cfg;
    Ok(ids)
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
    _state: &AppState,
    _name: &str,
    kind: &str,
    _plan: Option<&TaskCreatePlan>,
) -> Result<String, String> {
    match kind {
        "zepp-step" => Err("新建刷步任务需要先选择要绑定的账号".into()),
        other => Err(format!("未知任务类型: {other}")),
    }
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
    add_checkin_task_with_schedule_core(
        state,
        name,
        template_id,
        connection_id,
        config::Schedule::default_checkin(),
        None,
    )
}

/// 新建站点签到任务并使用调用方已校验的时间表。普通命令仍走默认时间表；
/// agent 草稿只有在用户确认后才会用这里保存其计划中的时间表。
pub(crate) fn add_checkin_task_with_schedule_core(
    state: &AppState,
    name: &str,
    template_id: &str,
    connection_id: &str,
    schedule: config::Schedule,
    expected_template_version: Option<u32>,
) -> Result<String, String> {
    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let tpl = template::resolve(&cfg, template_id)
        .ok_or_else(|| format!("未知签到模板: {template_id}"))?;
    if expected_template_version.is_some_and(|version| version != tpl.version) {
        return Err("签到模板已更新，请重新整理计划".into());
    }
    if expected_template_version.is_some() {
        let conn = cfg
            .site_connections
            .iter()
            .find(|c| c.id == connection_id && c.template == tpl.id)
            .ok_or("站点授权不存在，或不属于这个签到模板")?;
        if conn.auth_state != config::AUTH_OK || conn.account_id.is_empty() {
            return Err("站点授权不可用，请先重新连接站点账号".into());
        }
        let candidate = TaskConfig {
            id: String::new(),
            name: name.trim().to_string(),
            enabled: true,
            cloud: false,
            schedule: schedule.clone(),
            spec: TaskSpec::SiteCheckin {
                template: tpl.id.clone(),
                connection: connection_id.to_string(),
            },
        };
        if !crate::checkin::acceptance::eligible(&cfg, &candidate, false) {
            return Err("站点授权尚未通过自动签到验证".into());
        }
    }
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
        schedule,
        spec,
    });
    config::sanitize(&mut cfg)?;
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    state.sched.update_tracks(crate::app_state::tracks_of(&cfg));
    Ok(id)
}

/// 复制一项本机刷步或站点签到任务。新任务使用新 ID，并从本机执行状态开始。
pub fn duplicate_task_core(
    state: &AppState,
    task_id: &str,
    requested_name: Option<&str>,
) -> Result<String, String> {
    let mut current = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let source = current
        .tasks
        .iter()
        .find(|task| task.id == task_id)
        .ok_or_else(|| "要复制的任务已不存在，请重新整理计划".to_string())?;
    if source.cloud {
        return Err("云端任务不能通过本机复制，请先在任务卡切回本机".into());
    }
    if !matches!(
        source.spec,
        TaskSpec::ZeppStep { .. } | TaskSpec::SiteCheckin { .. }
    ) {
        return Err("目前只支持复制刷步和站点签到任务".into());
    }
    let base_name = requested_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("{} 副本", source.name));
    validate_task_name(&base_name)?;
    let mut name = base_name.clone();
    let mut suffix = 2;
    while current.tasks.iter().any(|task| task.name == name) {
        name = format!("{base_name} {suffix}");
        validate_task_name(&name)?;
        suffix += 1;
    }
    let mut duplicate = source.clone();
    duplicate.id = new_task_id(duplicate.spec.kind_id());
    duplicate.name = name;
    duplicate.enabled = true;
    duplicate.cloud = false;
    let id = duplicate.id.clone();
    let mut next = current.clone();
    next.tasks.push(duplicate);
    config::sanitize(&mut next)?;
    config::save(&state.data_dir, &next).map_err(|e| e.to_string())?;
    state
        .sched
        .update_tracks(crate::app_state::tracks_of(&next));
    *current = next;
    Ok(id)
}

#[tauri::command]
pub fn remove_task(app: AppHandle, state: State<AppState>, task_id: String) -> Result<(), String> {
    // 删之前先看清它是不是由云端执行：任务一删就查不到了，服务器上的凭据却还在
    let delegated = {
        let st = crate::cloud::store::load(&state.data_dir);
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.tasks
            .iter()
            .find(|t| t.id == task_id)
            .filter(|t| t.cloud)
            .map(|t| crate::cloud::creds::CredentialKey::of(t, &st))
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
    if daily && let Err(error) = super::forget_daily(&state.data_dir, task_id) {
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

    fn state_with_account(dir: &std::path::Path, enabled: bool) -> (AppState, String) {
        let cfg = config::AppConfig {
            accounts: vec![config::Account {
                id: "acc-1".into(),
                user: "13800138000".into(),
                password: "pw".into(),
                enabled,
            }],
            tasks: Vec::new(),
            ..config::AppConfig::default()
        };
        config::save(dir, &cfg).unwrap();
        (AppState::new(dir.to_path_buf(), cfg), "acc-1".into())
    }

    fn plan_for(account_ids: &[&str]) -> ZeppTaskPlan {
        ZeppTaskPlan {
            start_paused: false,
            schedule: config::Schedule {
                times: vec!["22:49".into(), "08:30".into(), "22:49".into()],
                weekdays: vec![5, 1],
                jitter_mins: 4,
            },
            account_ids: account_ids.iter().map(|id| id.to_string()).collect(),
            zepp: None,
        }
    }

    #[test]
    fn cloud_creation_never_starts_a_local_schedule() {
        let dir = fresh_dir("paused-plan");
        let (state, account) = state_with_account(&dir, true);
        let mut plan = plan_for(&[&account]);
        plan.start_paused = true;
        add_zepp_tasks_core(&state, "云端", &plan).unwrap();
        let saved = config::load(&dir);
        assert!(!saved.tasks[0].enabled && !saved.tasks[0].cloud);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_plan_is_saved_once_and_invalid_times_are_rejected_together() {
        let dir = fresh_dir("new-plan");
        let (state, account) = state_with_account(&dir, true);
        let mut plan = plan_for(&[&account]);
        let ids = add_zepp_tasks_core(&state, "  晚间  ", &plan).unwrap();
        assert_eq!(ids.len(), 1);
        let saved = config::load(&dir);
        let task = saved.tasks.iter().find(|t| t.id == ids[0]).unwrap();
        assert_eq!(task.name, "晚间");
        assert!(!task.cloud);
        assert_eq!(task.schedule.times, ["08:30", "22:49"]);
        assert_eq!(task.schedule.weekdays, [1, 5]);
        assert_eq!(task.schedule.jitter_mins, 4);
        assert!(
            matches!(&task.spec, TaskSpec::ZeppStep { account_id, .. } if account_id == &account),
            "单选任务应绑定选中的账号"
        );
        for invalid in ["24:00", "23:60", "01:02:03", "", "-0:30"] {
            plan.schedule.times[0] = invalid.into();
            assert!(add_zepp_tasks_core(&state, "", &plan).is_err());
        }
        assert_eq!(config::load(&dir).tasks, saved.tasks);
        assert_eq!(state.config.lock().unwrap().tasks, saved.tasks);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 多选账号保存时拆成 N 条单账号任务：一条任务只跑一个账号，名字带上脱敏账号区分。
    #[test]
    fn multi_select_splits_into_one_task_per_account() {
        let dir = fresh_dir("multi");
        let cfg = config::AppConfig {
            accounts: vec![
                config::Account {
                    id: "acc-a".into(),
                    user: "13800138000".into(),
                    password: "pw".into(),
                    enabled: true,
                },
                config::Account {
                    id: "acc-b".into(),
                    user: "alice@example.com".into(),
                    password: "pw".into(),
                    enabled: true,
                },
            ],
            tasks: Vec::new(),
            ..config::AppConfig::default()
        };
        config::save(&dir, &cfg).unwrap();
        let state = AppState::new(dir.clone(), cfg);
        let ids =
            add_zepp_tasks_core(&state, "刷步", &plan_for(&["acc-a", "acc-b", "acc-a"])).unwrap();
        assert_eq!(ids.len(), 2, "同一个账号重复选择只建一条任务");
        assert_ne!(ids[0], ids[1]);
        let saved = config::load(&dir);
        assert_eq!(saved.tasks.len(), 2);
        for (id, account, shown) in [
            (
                &ids[0],
                "acc-a",
                format!("刷步 · {}", config::mask_user("13800138000")),
            ),
            (
                &ids[1],
                "acc-b",
                format!("刷步 · {}", config::mask_user("alice@example.com")),
            ),
        ] {
            let task = saved.tasks.iter().find(|t| &t.id == id).unwrap();
            assert_eq!(task.name, shown);
            assert!(ids[0].starts_with("zepp-step"));
            assert!(matches!(
                &task.spec,
                TaskSpec::ZeppStep { account_id, step }
                    if account_id == account
                        && step.min_step == 18000
                        && step.max_step == 25000
                        && step.verify
                        && step.auto_bind
            ));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 任一账号不合法就整批拒绝，不留下半截任务。
    #[test]
    fn invalid_account_rejects_the_whole_batch_without_writing() {
        let dir = fresh_dir("batch-invalid");
        let cfg = config::AppConfig {
            accounts: vec![
                config::Account {
                    id: "acc-ok".into(),
                    user: "13800138000".into(),
                    password: "pw".into(),
                    enabled: true,
                },
                config::Account {
                    id: "acc-off".into(),
                    user: "alice@example.com".into(),
                    password: "pw".into(),
                    enabled: false,
                },
                config::Account {
                    id: "acc-nopw".into(),
                    user: "bob@example.com".into(),
                    password: String::new(),
                    enabled: true,
                },
            ],
            tasks: Vec::new(),
            ..config::AppConfig::default()
        };
        config::save(&dir, &cfg).unwrap();
        let state = AppState::new(dir.clone(), cfg);

        let err = add_zepp_tasks_core(&state, "", &plan_for(&[])).unwrap_err();
        assert!(err.contains("至少选择一个账号"), "{err}");
        let err = add_zepp_tasks_core(&state, "", &plan_for(&["  "])).unwrap_err();
        assert!(err.contains("请选择要绑定"), "{err}");
        for (ids, why) in [
            (vec!["acc-ok", "acc-gone"], "不存在"),
            (vec!["acc-ok", "acc-off"], "已停用"),
            (vec!["acc-ok", "acc-nopw"], "缺少密码"),
        ] {
            let err = add_zepp_tasks_core(&state, "", &plan_for(&ids)).unwrap_err();
            assert!(err.contains(why), "{err}");
            assert!(config::load(&dir).tasks.is_empty(), "被拒绝的批次不能落盘");
            assert!(state.config.lock().unwrap().tasks.is_empty());
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 回归守卫：`add_task` 曾经在同一把 config 锁上二次加锁，把自己锁死，
    /// 界面表现为「点新建任务就整窗卡死」。用超时把死锁变成失败，而不是挂住测试。
    #[test]
    fn add_task_does_not_self_deadlock() {
        let dir = fresh_dir("add-task");
        let (state, account) = state_with_account(&dir, true);
        let plan = plan_for(&[&account]);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let r = add_zepp_tasks_core(&state, "测试任务", &plan);
            let _ = tx.send(r);
        });

        let got = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("add_zepp_tasks 5 秒没返回：config 锁被自己二次加锁，界面会整窗卡死");
        let ids = got.expect("新增任务应当成功");
        assert_eq!(ids.len(), 1);
        assert!(
            ids[0].starts_with("zepp-step"),
            "任务 id 应以类型名开头: {ids:?}"
        );

        // 旧的 add_task 入口对刷步直接拒绝：不允许静默建出一条没绑账号的任务
        let legacy_dir = fresh_dir("legacy-add");
        let (state2, _) = state_with_account(&legacy_dir, true);
        let err = add_task_core(&state2, "x", "zepp-step", None).unwrap_err();
        assert!(err.contains("绑定"), "{err}");

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&legacy_dir);
    }

    #[test]
    fn recreated_tasks_never_inherit_a_deleted_cloud_identity() {
        let dir = fresh_dir("recreate");
        let (state, account) = state_with_account(&dir, true);
        let first = add_zepp_tasks_core(&state, "同名", &plan_for(&[&account])).unwrap()[0].clone();
        {
            let mut cfg = state.config.lock().unwrap();
            cfg.tasks[0].cloud = true;
            cfg.handoffs.insert(
                first.clone(),
                config::Handoff {
                    id: "old".into(),
                    version: 1,
                    cloud: true,
                    pending: false,
                    last: Default::default(),
                    claim_day: None,
                },
            );
            config::save(&dir, &cfg).unwrap();
        }
        remove_task_core(&state, &first).unwrap();
        let second =
            add_zepp_tasks_core(&state, "同名", &plan_for(&[&account])).unwrap()[0].clone();
        remove_task_core(&state, &second).unwrap();
        let third = add_zepp_tasks_core(&state, "同名", &plan_for(&[&account])).unwrap()[0].clone();
        assert_ne!(first, second);
        assert_ne!(first, third);
        assert_ne!(second, third);
        assert_eq!(config::load(&dir).tasks[0].id, third);
        assert_ne!(new_task_id(SITE_CHECKIN_ID), new_task_id(SITE_CHECKIN_ID));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 删除任务同样不能自锁，且删完要真的从配置里消失。
    #[test]
    fn remove_task_does_not_self_deadlock_and_takes_effect() {
        let dir = fresh_dir("rm-task");
        let (state, account) = state_with_account(&dir, true);
        let id =
            add_zepp_tasks_core(&state, "待删任务", &plan_for(&[&account])).unwrap()[0].clone();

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
        assert!(config::load(&dir).tasks.iter().all(|t| t.id != id));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
