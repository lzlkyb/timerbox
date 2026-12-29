use super::*;

#[test]
fn menu_bar_stays_busy_between_tasks_then_restores_the_schedule() {
    let dir = std::env::temp_dir().join(format!("timerbox_menu_{}", uuid::Uuid::new_v4()));
    let state = AppState::new(dir.clone(), AppConfig::default());
    let title = || tray_title(&state, "08:30");
    assert_eq!(title(), "TimerBox · 08:30");
    *state.running.lock().unwrap() =
        Some(crate::app_state::RunningTask::new("a", "隐私任务", "test"));
    assert_eq!(title(), "TimerBox · 执行中");
    state.running_all.store(true, Ordering::SeqCst);
    *state.running.try_lock().unwrap() = None;
    assert_eq!(title(), "TimerBox · 执行中");
    state.running_all.store(false, Ordering::SeqCst);
    assert_eq!(title(), "TimerBox · 08:30");
    let _ = std::fs::remove_dir_all(dir);
}

/// 时间表空着时「下次执行」怎么说：启用着的任务全由云端执行，不等于没设时间。
#[test]
fn an_empty_local_schedule_says_when_the_cloud_runs_it_instead() {
    let dir = std::env::temp_dir().join(format!("timerbox_nextrun_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();

    let mut local_cfg = AppConfig {
        accounts: vec![crate::config::Account {
            id: "acc-1".into(),
            user: "a@b.c".into(),
            password: "pw".into(),
            enabled: true,
        }],
        ..AppConfig::with_step_fixture()
    };
    if let crate::config::TaskSpec::ZeppStep { account_id, .. } = &mut local_cfg.tasks[0].spec {
        *account_id = "acc-1".into();
    }
    let local = AppState::new(dir.clone(), local_cfg.clone());
    assert!(
        next_run_text(&local).contains('（'),
        "有本地任务：是倒计时，如「08:30（10小时5分后）」"
    );

    let mut cfg = local_cfg;
    cfg.tasks[0].cloud = true;
    let delegated = AppState::new(dir.clone(), cfg);
    assert_eq!(next_run_text(&delegated), "由云端按计划执行");

    let _ = std::fs::remove_dir_all(&dir);
}

/// 算托盘文案时不能把 `last` 锁带出去。
///
/// 这是 mac 上「点全部执行后整窗未响应」的核心条件：`refresh_tray_title` 接下来
/// 要写托盘，而 tauri 在 macOS 上是**同步**回主线程（`run_item_main_thread!` 里
/// `rx.recv()`）。主线程此时可能正跑同步命令 `get_status`，它要读的正是这把锁 ——
/// 带出去一次，两边就互等到用户强杀进程。
///
/// 用 `try_lock` 断言「返回后有人能立刻拿到」，比断言「没死锁」更早、更直接：
/// 后者只能靠超时才失败，前者在单元测试里几十毫秒就能说明问题。
#[test]
fn tray_summary_releases_the_last_lock_before_returning() {
    let dir = std::env::temp_dir().join(format!("timerbox_tray_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let state = AppState::new(dir.clone(), AppConfig::default());

    // 先放一份上一轮结果，走到「有内容」那条分支（空的那条更容易过）
    {
        let mut last = state.last.lock().unwrap();
        *last = Some(LastRun {
            time: "2026-12-14 19:00".into(),
            trigger: "手动".into(),
            task_id: "t1".into(),
            task_name: "刷步".into(),
            results: Vec::new(),
            success: 1,
            failed: 0,
            checkin: None,
        });
    }

    let text = tray_summary(&state);
    assert!(text.contains("刷步"), "应该是上一轮的任务名: {text}");

    // 关键断言：函数返回后锁必须是放开的。拿不到就说明 guard 还活着。
    let free = state.last.try_lock();
    assert!(
        free.is_ok(),
        "tray_summary 返回后仍握着 last 锁 —— 写托盘时会把主线程一起锁死"
    );
    drop(free);

    let _ = std::fs::remove_dir_all(&dir);
}

/// 没跑过任务时也给一行字，不能让 tooltip 变成空串。
#[test]
fn tray_summary_says_never_ran_when_there_is_no_history() {
    let dir = std::env::temp_dir().join(format!("timerbox_tray2_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let state = AppState::new(dir.clone(), AppConfig::default());
    assert_eq!(tray_summary(&state), "尚未执行");
    let _ = std::fs::remove_dir_all(&dir);
}
