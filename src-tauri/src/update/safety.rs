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

use serde::Serialize;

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

/// 给前端看的活动快照。
///
/// 和 `BUSY:` 约定是同一套分类码，只是换了形状：那条是「点了安装被拒之后」才知道，
/// 这个是**打开弹框就查**，用户不必先失败一次。`state` 为 `idle` 时 `task` 是空串。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateActivity {
    /// idle / zepp / checkin / bind / other
    pub state: String,
    pub task: String,
}

impl From<InstallDecision> for UpdateActivity {
    fn from(decision: InstallDecision) -> Self {
        match decision {
            InstallDecision::Proceed => Self {
                state: "idle".into(),
                task: String::new(),
            },
            InstallDecision::Busy { kind, task } => Self {
                state: kind.code().into(),
                task,
            },
        }
    }
}

/// 主动预检：现在忙不忙、忙的是哪一个。
///
/// 走 [`probe`]，只判定不占位 —— 弹框开着的时候每 5 秒查一次，绝不能因此
/// 把执行锁拿住，否则定时任务在用户看更新的时候全部跑不了。
///
/// 这里只放纯逻辑；Tauri 命令定义在 `update::mod`，好让注册表里的路径
/// 统一成 `update::xxx`（`#[tauri::command]` 生成的宏符号不会随 `pub use` 走）。
pub fn activity(state: &AppState) -> UpdateActivity {
    probe(state).into()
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
#[path = "safety_tests.rs"]
mod tests;
