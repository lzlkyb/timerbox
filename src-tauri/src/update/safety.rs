//! 安装/重启前的忙碌判定。
//!
//! ## TimerBox 特有的风险
//!
//! 升级会 `app.exit(0)` 立刻结束进程。如果此刻正在刷步——正在 POST 提交、或刚提交完
//! 还没回读校验——结果是**云端状态不确定**：可能只提交了一半账号，也可能提交成功但
//! 本地日志没写下来，而 marker 已更新，当天不会再补跑。
//!
//! ## 判定口径：只有「正在做事」算忙
//!
//! 不做过度保守的判断。比如「有账号配置」不算忙、「窗口开着」不算忙——把它们算成忙
//! 会导致按钮永远停在「有任务在执行」，用户点多少次都推不动（cc-bridge 在这条上踩过
//! 两次）。这里只认两个信号：
//!
//! - `run_lock` 被持有：有任务在执行；
//! - `state.bind` 有值：有账号绑定在进行。绑定只持按授权的会话锁、**不占** `run_lock`，
//!   但进程一退，它开着的浏览器窗口就成了孤儿（还占着配置目录），这次登录也不会被
//!   保存 —— 所以同样要问过用户。
//!
//! ## 判定和「占位」必须一步完成
//!
//! `try_lock` 之后立刻放手的话，从判定通过到安装器启动之间，定时任务仍能插进来。
//! 窗口不到一秒，但后果是那一轮执行停在半截。所以 [`arm`] 在拿到执行锁的同一刻
//! 立起 `installing` 标记：执行入口看到标记就不开始，安装失败返回时再放倒。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, TryLockError};

use crate::app_state::AppState;

/// 忙碌的原因。前端据此给出**对得上**的后果说明 ——
/// 「云端步数可能只写了一半」对签到和账号绑定都不成立。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusyKind {
    /// 刷步：中断后云端步数可能只写了一半
    Zepp,
    /// 站点签到：中断后这一轮的结果可能没有记下来
    Checkin,
    /// 账号绑定：这次站点登录不会被保存
    Bind,
    /// 启动时的签到核实，或来源不明
    Other,
}

impl BusyKind {
    /// 写进 `BUSY:` 约定里的机器可读分类码。
    pub fn code(self) -> &'static str {
        match self {
            Self::Zepp => "zepp",
            Self::Checkin => "checkin",
            Self::Bind => "bind",
            Self::Other => "other",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallDecision {
    /// 空闲，可以立即安装
    Proceed,
    /// 有任务在跑或有账号绑定在进行，安装会打断它
    Busy { kind: BusyKind, task: String },
}

impl InstallDecision {
    /// 写进命令错误里的忙碌说明。
    ///
    /// `BUSY:` 前缀是前后端的约定，前端据此给「仍要更新」；中间一段是分类码
    /// （决定后果说明），最后是名称。
    pub fn busy_message(&self) -> String {
        match self {
            Self::Proceed => String::new(),
            Self::Busy { kind, task } => format!("BUSY:{}:{task}", kind.code()),
        }
    }
}

/// 「安装中」标记的守卫。
///
/// 安装器失败、安装线程返回时放倒标记，任务恢复可执行。安装成功时进程被
/// 安装器接管、随即退出，这个析构不会运行 —— 标记保持立着直到进程消失。
#[derive(Debug)]
pub struct InstallArmed(Arc<AtomicBool>);

impl Drop for InstallArmed {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// 只判定、不占位。拿不到锁说明有人在跑；拿到锁说明空闲，且**立刻释放**。
///
/// 只给排查与测试用：安装路径走 [`arm`]，判定之后不放锁。
pub fn probe(state: &AppState) -> InstallDecision {
    match state.run_lock.try_lock() {
        Ok(guard) => {
            // 探测到空闲就立刻放手，不把锁带出这个函数
            drop(guard);
            binding_or_proceed(state)
        }
        Err(TryLockError::WouldBlock) => running(state),
        // 锁被毒化 = 之前有执行过程 panic 过。此时没有线程持有它，
        // 当成空闲处理（否则一次 panic 会让更新按钮永久失效）。
        Err(TryLockError::Poisoned(_)) => binding_or_proceed(state),
    }
}

/// 判定并立起「安装中」标记。忙碌且没有强制时返回 `Err`，标记不立。
///
/// `Ok` 或 `force` 压过忙碌时标记已经立起，调用方必须把 [`InstallArmed`] 带到
/// 安装线程里去。
pub fn arm(state: &AppState, force: bool) -> Result<InstallArmed, InstallDecision> {
    let decision = check_and_arm(state);
    log::info!("更新安装探测：{decision:?}（force={force}）");
    match decision {
        InstallDecision::Proceed => {}
        busy if !force => return Err(busy),
        // 用户明确选择「仍要更新」：压过忙碌，照常立标记 ——
        // 此后到进程退出之前，不再放新的任务进来
        InstallDecision::Busy { .. } => state.installing.store(true, Ordering::SeqCst),
    }
    Ok(InstallArmed(Arc::clone(&state.installing)))
}

/// 判定与立标记在同一组锁底下完成。
fn check_and_arm(state: &AppState) -> InstallDecision {
    // 拿到执行锁才说明没有任务在跑；拿着它的这段时间里立标记，定时任务插不进来
    let held = match state.run_lock.try_lock() {
        Ok(guard) => Some(guard),
        Err(TryLockError::WouldBlock) => None,
        // 锁被毒化：没有线程持有它，拿回来照常用（lock 不会阻塞）
        Err(TryLockError::Poisoned(_)) => {
            Some(state.run_lock.lock().unwrap_or_else(|e| e.into_inner()))
        }
    };
    let Some(_guard) = held else {
        return running(state);
    };
    // 绑定的开始（检查 `installing` → 写入 `state.bind`）在同一把 `bind` 锁底下做
    // （`start_site_bind`），所以「没有绑定」和「立起标记」是互斥的：谁先拿到谁定。
    let binding = state.bind.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(progress) = binding.as_ref() {
        return InstallDecision::Busy {
            kind: BusyKind::Bind,
            task: format!("{} 账号绑定", progress.site),
        };
    }
    state.installing.store(true, Ordering::SeqCst);
    InstallDecision::Proceed
}

fn binding_or_proceed(state: &AppState) -> InstallDecision {
    // 毒化的锁里可能还留着「绑定中」：跳过不看就会在用户正登录时开始安装
    match state.bind.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        Some(progress) => InstallDecision::Busy {
            kind: BusyKind::Bind,
            task: format!("{} 账号绑定", progress.site),
        },
        None => InstallDecision::Proceed,
    }
}

/// 执行锁被持有：按此刻在跑的任务报。`last` 是上一轮的结果，任务跑着的时候
/// 它还是旧的，不能拿它当名字。
fn running(state: &AppState) -> InstallDecision {
    let current = state
        .running
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    match current {
        Some(task) => InstallDecision::Busy {
            kind: match task.kind.as_str() {
                crate::config::ZEPP_STEP_ID => BusyKind::Zepp,
                crate::config::SITE_CHECKIN_ID => BusyKind::Checkin,
                _ => BusyKind::Other,
            },
            task: task.task_name,
        },
        None => InstallDecision::Busy {
            // 锁被持有但没有登记：调度线程正处在「拿到锁」与「登记」之间
            kind: BusyKind::Other,
            task: "定时任务".into(),
        },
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
}
