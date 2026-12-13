//! [`super`](super) 的预检单测。
//!
//! 单独成文件是为了让 `safety.rs` 留在 400 行红线内。

use super::*;
use std::path::PathBuf;

fn state() -> AppState {
    AppState::new(PathBuf::from("."), crate::config::AppConfig::default())
}

#[test]
fn idle_state_proceeds() {
    let s = state();
    assert_eq!(probe(&s), InstallDecision::Proceed);
}

#[test]
fn running_task_blocks_install() {
    let s = state();
    let _held = s.run_lock.lock().unwrap();
    assert!(matches!(probe(&s), InstallDecision::Busy { .. }));
}

#[test]
fn probe_releases_lock_so_execution_can_start() {
    // 探测后必须放手：否则「检查完可以更新 → 用户取消 → 定时任务再也跑不了」
    let s = state();
    assert_eq!(probe(&s), InstallDecision::Proceed);
    assert!(s.run_lock.try_lock().is_ok(), "探测不应留下持锁");
}

#[test]
fn poisoned_lock_does_not_block_forever() {
    // 执行线程 panic 会毒化 run_lock；不能让更新按钮永久失效
    let s = std::sync::Arc::new(state());
    let clone = std::sync::Arc::clone(&s);
    let _ = std::thread::spawn(move || {
        let _g = clone.run_lock.lock().unwrap();
        panic!("模拟执行时崩溃");
    })
    .join();
    assert_eq!(probe(&s), InstallDecision::Proceed);
}

/// 绑定只持按授权的会话锁、不占 `run_lock`。只看执行锁会把它判成空闲，
/// 进程一退浏览器窗口就成了孤儿。
#[test]
fn account_binding_counts_as_busy_even_without_run_lock() {
    let s = state();
    *s.bind.lock().unwrap() = Some(crate::app_state::BindProgress {
        template: "agentrouter.daily-login".into(),
        site: "AgentRouter".into(),
        reauth: false,
    });
    assert!(s.run_lock.try_lock().is_ok(), "绑定不占执行锁");
    assert_eq!(
        probe(&s),
        InstallDecision::Busy {
            kind: BusyKind::Bind,
            task: "AgentRouter 账号绑定".into()
        }
    );
}

/// 名字要报此刻在跑的那个，不能拿上一轮的结果充数；刷步与签到分开报，
/// 前端的后果说明才对得上。
#[test]
fn busy_report_names_the_running_task_not_the_previous_run() {
    let s = state();
    *s.last.lock().unwrap() = Some(crate::app_state::LastRun {
        time: "08:30".into(),
        trigger: "定时".into(),
        task_id: "zepp-step".into(),
        task_name: "上一轮的刷步".into(),
        results: Vec::new(),
        success: 1,
        failed: 0,
        checkin: None,
    });
    let _held = s.run_lock.lock().unwrap();
    *s.running.lock().unwrap() = Some(crate::app_state::RunningTask {
        task_id: "site-checkin".into(),
        task_name: "每日签到".into(),
        kind: crate::config::SITE_CHECKIN_ID.into(),
    });
    assert_eq!(
        probe(&s),
        InstallDecision::Busy {
            kind: BusyKind::Checkin,
            task: "每日签到".into()
        }
    );
}

/// 判定与立标记一步完成：拿到 `Ok` 的那一刻起，执行入口就该看到标记。
#[test]
fn arming_raises_the_flag_atomically_and_dropping_it_clears() {
    let s = state();
    assert!(!s.installing.load(Ordering::SeqCst));
    let armed = arm(&s, false).expect("空闲时应放行");
    assert!(
        s.installing.load(Ordering::SeqCst),
        "判定通过的同一刻标记必须已立起"
    );
    drop(armed);
    assert!(
        !s.installing.load(Ordering::SeqCst),
        "安装失败返回时要放倒标记"
    );
}

/// 忙碌且没有强制：不放行，也不立标记（否则任务从此再也跑不了）。
#[test]
fn busy_without_force_never_raises_the_flag() {
    let s = state();
    let _held = s.run_lock.lock().unwrap();
    let refused = arm(&s, false).expect_err("有任务在跑时应拦下");
    assert_eq!(
        refused,
        InstallDecision::Busy {
            kind: BusyKind::Other,
            task: "定时任务".into()
        }
    );
    assert!(
        !s.installing.load(Ordering::SeqCst),
        "被拦下时不能立标记，否则任务从此再也跑不了"
    );
}

/// 「仍要更新」压过忙碌：照常立标记，此后到进程退出不再放新任务进来。
#[test]
fn force_overrides_busy_and_still_arms() {
    let s = state();
    let _held = s.run_lock.lock().unwrap();
    let armed = arm(&s, true).expect("强制应放行");
    assert!(s.installing.load(Ordering::SeqCst));
    drop(armed);
    assert!(!s.installing.load(Ordering::SeqCst));
}

/// 预检与安装判定必须同一口径。两处算得不一样，用户就会遇到
/// 「弹框写着可以更新，点下去被拒」这种自相矛盾的界面。
#[test]
fn activity_uses_the_same_verdict_as_install() {
    let s = state();
    assert_eq!(
        UpdateActivity::from(probe(&s)),
        UpdateActivity {
            state: "idle".into(),
            task: String::new()
        }
    );

    let _held = s.run_lock.lock().unwrap();
    *s.running.lock().unwrap() = Some(crate::app_state::RunningTask {
        task_id: crate::config::ZEPP_STEP_ID.into(),
        task_name: "每日刷步".into(),
        kind: crate::config::ZEPP_STEP_ID.into(),
    });
    assert_eq!(
        UpdateActivity::from(probe(&s)),
        UpdateActivity {
            state: "zepp".into(),
            task: "每日刷步".into()
        }
    );
}

/// 弹框开着时每 5 秒查一次；预检要是留下持锁，这段时间里定时任务全停。
#[test]
fn activity_probe_never_holds_the_run_lock() {
    let s = state();
    let _ = UpdateActivity::from(probe(&s));
    assert!(s.run_lock.try_lock().is_ok(), "预检不应留下持锁");
}
