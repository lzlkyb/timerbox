//! [`super`](super) 的预检单测。
//!
//! 单独成文件是为了让 `safety.rs` 留在 400 行红线内。

use super::*;
use crate::app_state::{BindProgress, RunningTask};
use crate::config::{SITE_CHECKIN_ID, ZEPP_STEP_ID};
use std::path::PathBuf;

fn state() -> AppState {
    AppState::new(PathBuf::from("."), crate::config::AppConfig::default())
}

fn zepp() -> RunningTask {
    RunningTask::new(ZEPP_STEP_ID, "每日刷步", ZEPP_STEP_ID)
}

fn binding() -> BindProgress {
    BindProgress::new("agentrouter.daily-login", "AgentRouter", false)
}

fn finished_zepp_activity(s: &AppState) -> UpdateActivity {
    let _held = s.run_lock.lock().unwrap();
    *s.running.lock().unwrap() = Some(zepp());
    let first = activity(s);
    *s.running.lock().unwrap() = None;
    first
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
fn confirmation_cannot_interrupt_a_second_run_of_the_same_task() {
    let s = state();
    let first = finished_zepp_activity(&s);
    let _held = s.run_lock.lock().unwrap();
    *s.running.lock().unwrap() = Some(zepp());
    let second = activity(&s);
    assert_eq!(first.task, second.task);
    assert_ne!(first.id, second.id);
    let busy = arm(&s, first.id.as_deref()).expect_err("上一轮确认不能中断同名的下一轮");
    assert_eq!(busy.busy_message(), "BUSY:zepp:每日刷步");
    assert!(!s.installing.load(Ordering::SeqCst));
    assert!(arm(&s, second.id.as_deref()).is_ok());
}

#[test]
fn stale_confirmation_reports_the_new_task_then_allows_idle_install() {
    let s = state();
    let first = finished_zepp_activity(&s).id.unwrap();
    {
        let _held = s.run_lock.lock().unwrap();
        *s.running.lock().unwrap() = Some(RunningTask::new("b", "签到 B", SITE_CHECKIN_ID));
        let busy = arm(&s, Some(&first)).unwrap_err();
        assert_eq!(busy.busy_message(), "BUSY:checkin:签到 B");
        assert!(!s.installing.load(Ordering::SeqCst));
        *s.running.lock().unwrap() = None;
    }
    assert!(arm(&s, Some(&first)).is_ok());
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
    *s.bind.lock().unwrap() = Some(binding());
    assert!(s.run_lock.try_lock().is_ok(), "绑定不占执行锁");
    let busy = arm(&s, None).unwrap_err();
    assert_eq!(busy.busy_message(), "BUSY:bind:AgentRouter 账号绑定");
    assert_eq!(UpdateActivity::from(busy), activity(&s));
}

#[test]
fn rebinding_the_same_site_requires_new_confirmation() {
    let s = state();
    *s.bind.lock().unwrap() = Some(binding());
    let first = activity(&s).id.unwrap();
    *s.bind.lock().unwrap() = Some(binding());
    let second = activity(&s).id.unwrap();
    assert_ne!(first, second);
    assert!(arm(&s, Some(&first)).is_err());
    assert!(!s.installing.load(Ordering::SeqCst));
    assert!(arm(&s, Some(&second)).is_ok());
}

#[test]
fn confirming_one_activity_cannot_interrupt_two() {
    let s = state();
    let _held = s.run_lock.lock().unwrap();
    *s.running.lock().unwrap() = Some(zepp());
    let task_id = activity(&s).id.unwrap();
    *s.bind.lock().unwrap() = Some(binding());
    assert_eq!(activity(&s).id, None);
    assert!(arm(&s, Some(&task_id)).is_err());
    assert!(!s.installing.load(Ordering::SeqCst));
}

/// 只比对 ID 仍可能在立标记前换人。用 try_lock 检查这个窗口，不靠线程时序碰运气。
#[test]
fn activity_cannot_be_replaced_during_the_install_decision() {
    let s = state();
    {
        let _held = s.run_lock.lock().unwrap();
        *s.running.lock().unwrap() = Some(zepp());
        with_activity(&s, |_| {
            assert!(s.running.try_lock().is_err());
            assert!(s.bind.try_lock().is_err());
        });
        *s.running.lock().unwrap() = None;
    }
    *s.bind.lock().unwrap() = Some(binding());
    with_activity(&s, |_| {
        assert!(s.run_lock.try_lock().is_err());
        assert!(s.bind.try_lock().is_err());
    });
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
    *s.running.lock().unwrap() = Some(RunningTask::new(
        "site-checkin",
        "每日签到",
        SITE_CHECKIN_ID,
    ));
    assert_eq!(probe(&s).busy_message(), "BUSY:checkin:每日签到");
}

/// 判定与立标记一步完成：拿到 `Ok` 的那一刻起，执行入口就该看到标记。
#[test]
fn arming_raises_the_flag_atomically_and_dropping_it_clears() {
    let s = state();
    assert!(!s.installing.load(Ordering::SeqCst));
    let armed = arm(&s, None).expect("空闲时应放行");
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

#[test]
fn unregistered_execution_cannot_be_confirmed() {
    let s = state();
    let _held = s.run_lock.lock().unwrap();
    assert_eq!(activity(&s).id, None);
    assert!(arm(&s, Some("old")).is_err());
    let refused = arm(&s, None).expect_err("有任务在跑时应拦下");
    assert_eq!(
        refused,
        InstallDecision::Busy {
            kind: BusyKind::Other,
            task: "定时任务".into(),
            id: None,
        }
    );
    assert!(
        !s.installing.load(Ordering::SeqCst),
        "被拦下时不能立标记，否则任务从此再也跑不了"
    );
}

#[test]
fn only_the_current_activity_id_can_arm_during_execution() {
    let s = state();
    let _held = s.run_lock.lock().unwrap();
    *s.running.lock().unwrap() = Some(zepp());
    let id = activity(&s).id.unwrap();
    assert!(arm(&s, None).is_err());
    assert!(arm(&s, Some(ZEPP_STEP_ID)).is_err());
    assert!(!s.installing.load(Ordering::SeqCst));
    let armed = arm(&s, Some(&id)).expect("确认本轮执行后应放行");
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
        serde_json::to_value(activity(&s)).unwrap(),
        serde_json::json!({ "state": "idle", "task": "" })
    );

    let _held = s.run_lock.lock().unwrap();
    *s.running.lock().unwrap() = Some(zepp());
    let id = activity(&s).id.unwrap();
    assert!(!id.is_empty());
    assert_eq!(
        serde_json::to_value(activity(&s)).unwrap(),
        serde_json::json!({ "state": "zepp", "task": "每日刷步", "id": id })
    );
    assert_eq!(
        UpdateActivity::from(arm(&s, None).unwrap_err()),
        activity(&s)
    );
}

/// 弹框开着时每 5 秒查一次；预检要是留下持锁，这段时间里定时任务全停。
#[test]
fn activity_probe_never_holds_the_run_lock() {
    let s = state();
    let _ = UpdateActivity::from(probe(&s));
    assert!(s.run_lock.try_lock().is_ok(), "预检不应留下持锁");
}
