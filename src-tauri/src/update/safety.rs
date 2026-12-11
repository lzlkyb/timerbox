//! 安装/重启前的忙碌判定。
//!
//! ## TimerBox 特有的风险
//!
//! 升级会 `app.exit(0)` 立刻结束进程。如果此刻正在刷步——正在 POST 提交、或刚提交完
//! 还没回读校验——结果是**云端状态不确定**：可能只提交了一半账号，也可能提交成功但
//! 本地日志没写下来，而 marker 已更新，当天不会再补跑。
//!
//! ## 判定口径：只有「正在执行任务」算忙
//!
//! 不做过度保守的判断。比如「有账号配置」不算忙、「窗口开着」不算忙——把它们算成忙
//! 会导致按钮永远停在「有任务在执行」，用户点多少次都推不动（cc-bridge 在这条上踩过
//! 两次）。这里只认一个信号：`run_lock` 被持有。

use std::sync::TryLockError;

use crate::app_state::AppState;

#[derive(Debug, PartialEq, Eq)]
pub enum InstallDecision {
    /// 空闲，可以立即安装
    Proceed,
    /// 正在执行任务，安装会打断它
    Busy { task: Option<String> },
}

/// 判定 + 落日志。
///
/// 「点了立即更新没反应」这类反馈最需要现场：日志里必须能看出当时是否持有
/// `run_lock`、挡住它的任务名是什么。日志写在本模块而不是调用方，便于按 target 过滤。
pub fn probe_logged(state: &AppState) -> InstallDecision {
    let decision = probe(state);
    log::info!("更新安装探测：{decision:?}");
    decision
}

/// 探测当前是否有任务在跑。
///
/// `try_lock` 是关键：拿不到锁说明有人在跑；拿到锁说明空闲，且**必须立刻释放**，
/// 否则探测本身会占住 `run_lock`，让接下来的执行排队。
pub fn probe(state: &AppState) -> InstallDecision {
    match state.run_lock.try_lock() {
        Ok(guard) => {
            // 探测到空闲就立刻放手，不把锁带出这个函数
            drop(guard);
            InstallDecision::Proceed
        }
        Err(TryLockError::WouldBlock) => {
            let task = state
                .last
                .lock()
                .ok()
                .and_then(|l| l.as_ref().map(|x| x.task_name.clone()));
            InstallDecision::Busy { task }
        }
        // 锁被毒化 = 之前有执行过程 panic 过。此时没有线程持有它，
        // 当成空闲处理（否则一次 panic 会让更新按钮永久失效）。
        Err(TryLockError::Poisoned(_)) => InstallDecision::Proceed,
    }
}

#[cfg(test)]
mod tests {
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
}
