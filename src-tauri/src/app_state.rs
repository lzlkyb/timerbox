//! 全局状态：配置、调度器、执行互斥锁、数据目录。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;

use crate::config::AppConfig;
use crate::runner::AccountResult;
use crate::scheduler::{SchedulerState, TrackSeed};
use crate::supervisor::Supervisor;
use serde::Serialize;

pub struct AppState {
    pub data_dir: PathBuf,
    pub config: Mutex<AppConfig>,
    pub sched: Arc<SchedulerState>,
    /// 防止手动/定时并发执行（按任务分别加锁会让"同一份 token 缓存被两个任务同时写"）
    pub run_lock: Mutex<()>,
    /// 最近一次执行结果，供 UI 状态栏读取
    pub last: Mutex<Option<LastRun>>,
    /// 调度线程的监管句柄。
    ///
    /// 存这里而不是就地丢弃有两个原因：一是 `Supervisor` 被 drop 只是放弃 join 句柄，
    /// 线程本身还在跑，但退出时就没人能 `stop()` 它；二是将来加第二个后台任务
    /// （比如定时检查更新）时，同一处管理它们的生命周期。
    pub scheduler_guard: Mutex<Option<Supervisor>>,
    /// 每个站点授权一把的会话锁（连接 id -> 锁）。
    ///
    /// Chromium 的配置目录同一时刻只能被一个浏览器进程使用：第二次启动不会得到
    /// 新的调试端口，而是把请求转交给已经在跑的那个进程然后自己退出。
    /// 绑定账号与自动签到可能撞车，所以按授权分别加锁 —— 不能复用 `run_lock`，
    /// 否则用户开着授权窗口的十分钟里，所有刷步任务都得排队。
    profile_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// 正在进行的账号绑定（同一时刻只允许一个）
    pub bind: Mutex<Option<BindProgress>>,
    /// 通知正在进行的绑定尽快收尾
    pub bind_cancel: Arc<AtomicBool>,
    /// 更新安装进行中（判定通过 → 进程退出）。
    ///
    /// 执行入口看到它就不开始新一轮：安装器一接手进程就没了，这时候开跑的
    /// 刷步/签到会停在半截 —— 云端可能已提交、本地却没回读也没记日志。
    pub installing: Arc<AtomicBool>,
    /// 「执行全部」正在排队。托盘菜单连点几下不该让所有任务跑上好几遍。
    pub running_all: AtomicBool,
    /// 此刻正在执行的任务。
    ///
    /// 安装前的忙碌判定要报得准，而 `last` 是**上一轮**的结果 —— 任务跑着的时候
    /// 它还是旧的。界面上的「正在执行」也读这里，不靠配对开始/结束事件。
    pub running: Mutex<Option<RunningTask>>,
    /// 这次启动读配置时出的状况与做过的补救（见 [`crate::config::LoadNote`]）。
    ///
    /// 读不出来、文件损坏、找回留档，都得让用户看见：否则他看到的只是一个
    /// 「账号和任务都不见了」的空界面，不知道原文件还在、修改也没有保存。
    pub config_notes: Mutex<Vec<crate::config::LoadNote>>,
    /// 前端是否存在未提交的输入（新增账号表单填了一半等）。
    ///
    /// 关窗时用它决定「销毁」还是「隐藏」：销毁能省下整个 WebView2 进程组（约 90MB），
    /// 但会丢掉 DOM 状态。宁可这一次不省内存，也不能静默吞掉用户刚敲进去的内容。
    pub dirty: Arc<AtomicBool>,
    /// 是否是用户主动选择「退出」。
    ///
    /// 关窗销毁最后一个窗口后，Tauri 会触发 `ExitRequested` 并默认退出进程 ——
    /// 对一个托盘常驻应用来说这是灾难：关个窗口就把定时任务全停了，而且用户
    /// 完全不会意识到。所以除了托盘「退出」，其余情况一律 `prevent_exit()`。
    pub quitting: Arc<AtomicBool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LastRun {
    pub time: String,
    pub trigger: String,
    pub task_id: String,
    pub task_name: String,
    pub results: Vec<AccountResult>,
    pub success: usize,
    pub failed: usize,
    /// 站点签到的结果；刷步任务没有
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkin: Option<crate::checkin::CheckinResult>,
}

/// 进行中的账号绑定，供界面显示「请在弹出的窗口里完成登录」。
#[derive(Debug, Clone, Serialize)]
pub struct BindProgress {
    /// 同一站点重新绑定也要重新确认中断。仅更新预检对外提供这个标识。
    #[serde(skip)]
    pub activity_id: String,
    pub template: String,
    pub site: String,
    /// 绑定新账号，还是给已有授权重新登录
    pub reauth: bool,
}

impl BindProgress {
    pub fn new(template: &str, site: &str, reauth: bool) -> Self {
        Self {
            activity_id: uuid::Uuid::new_v4().to_string(),
            template: template.into(),
            site: site.into(),
            reauth,
        }
    }
}

/// 此刻正在执行的任务。`kind` 是任务类型 id（`zepp-step` / `site-checkin`），
/// 启动时的签到核实用 `recover`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunningTask {
    /// 每轮执行独立生成，避免上一次确认沿用到同一任务的重试。
    #[serde(skip)]
    pub activity_id: String,
    pub task_id: String,
    pub task_name: String,
    pub kind: String,
}

impl RunningTask {
    pub fn new(task_id: &str, task_name: &str, kind: &str) -> Self {
        Self {
            activity_id: uuid::Uuid::new_v4().to_string(),
            task_id: task_id.into(),
            task_name: task_name.into(),
            kind: kind.into(),
        }
    }
}

/// 配置 -> 调度轨道。放在这里而不是各调用点各拼一份，避免漏字段。
pub fn tracks_of(cfg: &AppConfig) -> Vec<TrackSeed> {
    cfg.tasks
        .iter()
        .filter(|t| is_schedulable(cfg, t))
        .map(|t| TrackSeed {
            task_id: t.id.clone(),
            name: t.name.clone(),
            times: t.schedule.times.clone(),
            weekdays: t.schedule.weekdays.clone(),
            jitter_mins: t.schedule.jitter_mins,
        })
        .collect()
}

/// 任务此刻进不进调度。
///
/// 启用是前提；由云端执行的任务不在这台电脑上跑（云端按同一份计划代为执行，
/// 两边都跑就成了同一天签两次、刷两次步）；签到任务还要有授权记录。
/// 解绑之后任务还留着（开关是用户的意图，不替他做主），但它跑不了 ——
/// 排在时间表上只会在到点时白跑一趟。
pub fn is_schedulable(cfg: &AppConfig, task: &crate::config::TaskConfig) -> bool {
    !task.cloud
        && task.enabled
        && match &task.spec {
            crate::config::TaskSpec::ZeppStep { account_id, .. } => {
                cfg.zepp_account_of(account_id).is_ok()
            }
            _ => true,
        }
        && crate::checkin::acceptance::eligible(cfg, task, false)
}

/// 这台电脑的时间表上一个任务都没有时，「下次执行」那一栏怎么说。
///
/// 启用着的任务都由云端执行时说「由云端按计划执行」：时间是设了的，只是不在这台
/// 电脑上跑。照搬 [`scheduler::next_run_label`] 的「未设置执行时间」会让人以为计划丢了。
pub fn idle_label(cfg: &AppConfig) -> &'static str {
    if cfg
        .tasks
        .iter()
        .any(|t| t.cloud && t.enabled && !t.schedule.times.is_empty())
    {
        "由云端按计划执行"
    } else if cfg.tasks.iter().any(|t| {
        t.enabled
            && !t.cloud
            && !t.schedule.times.is_empty()
            && t.spec.checkin_ref().is_some()
            && !is_schedulable(cfg, t)
    }) {
        "等待站点授权或跨日验证"
    } else {
        "未设置执行时间"
    }
}

impl AppState {
    pub fn new(data_dir: PathBuf, config: AppConfig) -> Self {
        let sched = SchedulerState::new(tracks_of(&config));
        Self {
            data_dir,
            config: Mutex::new(config),
            sched: Arc::new(sched),
            run_lock: Mutex::new(()),
            last: Mutex::new(None),
            scheduler_guard: Mutex::new(None),
            profile_locks: Mutex::new(HashMap::new()),
            bind: Mutex::new(None),
            bind_cancel: Arc::new(AtomicBool::new(false)),
            installing: Arc::new(AtomicBool::new(false)),
            running_all: AtomicBool::new(false),
            running: Mutex::new(None),
            config_notes: Mutex::new(Vec::new()),
            dirty: Arc::new(AtomicBool::new(false)),
            quitting: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 取某个站点授权的会话锁，没有就建一把。
    pub fn profile_lock(&self, conn_id: &str) -> Arc<Mutex<()>> {
        let mut locks = self.profile_locks.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(locks.entry(conn_id.to_string()).or_default())
    }

    /// 启动调度线程并把监管句柄收好。
    ///
    /// 必须 `manage` 之后才调用（命令层会通过 `State<AppState>` 取），否则
    /// `trigger_task` 里拿不到状态会直接跳过执行。
    pub fn start_scheduler(&self, app: &tauri::AppHandle) {
        let sup =
            crate::scheduler::spawn(app.clone(), Arc::clone(&self.sched), self.data_dir.clone());
        *self
            .scheduler_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(sup);
    }

    /// 记下读配置时出的状况，由 `get_status` 带给界面。
    pub fn note_config_load(&self, notes: Vec<crate::config::LoadNote>) {
        if !notes.is_empty() {
            *self.config_notes.lock().unwrap_or_else(|e| e.into_inner()) = notes;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_load_notes_are_kept_for_the_status_call() {
        let s = AppState::new(PathBuf::from("."), AppConfig::default());
        assert!(s.config_notes.lock().unwrap().is_empty());
        // 没出状况就不记：界面据此判断「无需提示」
        s.note_config_load(Vec::new());
        assert!(s.config_notes.lock().unwrap().is_empty());

        s.note_config_load(vec![crate::config::LoadNote::Unreadable("被占用".into())]);
        let notes = s.config_notes.lock().unwrap();
        assert!(matches!(
            notes.as_slice(),
            [crate::config::LoadNote::Unreadable(_)]
        ));
        assert!(notes[0].describe().contains("不会保存"));
    }

    /// 由云端执行的任务不进本地的时间表：定时、启动补跑、重试都从这张表里取任务。
    /// 它仍是启用的 —— 开关是用户的意图，不替他做主。
    #[test]
    fn a_task_delegated_to_the_cloud_is_not_scheduled_locally() {
        let mut cfg = AppConfig {
            accounts: vec![crate::config::Account {
                id: "acc-1".into(),
                user: "a@b.c".into(),
                password: "pw".into(),
                enabled: true,
            }],
            ..AppConfig::default()
        };
        if let crate::config::TaskSpec::ZeppStep { account_id, .. } = &mut cfg.tasks[0].spec {
            *account_id = "acc-1".into();
        }
        cfg.tasks.push(crate::config::TaskConfig {
            id: "zepp-step-2".into(),
            name: "云端的刷步".into(),
            cloud: true,
            spec: crate::config::TaskSpec::ZeppStep {
                account_id: "acc-1".into(),
                min_step: 18_000,
                max_step: 25_000,
                verify: true,
                auto_bind: true,
            },
            ..crate::config::TaskConfig::default_zepp_step()
        });
        let tracks = tracks_of(&cfg);
        assert_eq!(
            tracks
                .iter()
                .map(|t| t.task_id.as_str())
                .collect::<Vec<_>>(),
            ["zepp-step"],
            "云端任务不在时间表上，本地任务照常"
        );
        assert!(!is_schedulable(&cfg, &cfg.tasks[1]));
        assert!(cfg.tasks[1].enabled);

        // 改回本地执行就回到时间表上
        cfg.tasks[1].cloud = false;
        assert_eq!(tracks_of(&cfg).len(), 2);
    }

    /// 启用着的任务全由云端执行时，托盘与状态栏的「下次执行」不能说「未设置执行时间」。
    #[test]
    fn an_all_delegated_schedule_says_so_instead_of_no_times_set() {
        let mut cfg = AppConfig::default();
        assert_eq!(idle_label(&cfg), "未设置执行时间", "没有任务由云端执行");

        cfg.tasks[0].cloud = true;
        assert_eq!(idle_label(&cfg), "由云端按计划执行");

        // 云端任务是关着的、或者没设时间：都算不上「由云端按计划执行」
        cfg.tasks[0].enabled = false;
        assert_eq!(idle_label(&cfg), "未设置执行时间");
        cfg.tasks[0].enabled = true;
        cfg.tasks[0].schedule.times.clear();
        assert_eq!(idle_label(&cfg), "未设置执行时间");

        let empty = AppConfig {
            tasks: Vec::new(),
            ..AppConfig::default()
        };
        assert_eq!(idle_label(&empty), "未设置执行时间", "一个任务都没有");
    }
}
