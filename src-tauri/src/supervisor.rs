//! 后台常驻线程的 panic 自愈。
//!
//! ## 问题是什么
//!
//! 定时调度跑在一条自己的线程上（`scheduler::spawn`）。Rust 的 panic 只终止**当前
//! 线程**，主线程毫不知情：窗口照常显示「下次 08:30」、托盘照常在、日志里可能一行
//! 都没有——但那条线程已经死了，再也不会执行任何任务。
//!
//! 这是最难排查的故障形态：**软件看起来完全正常**。用户唯一能感知的是「今天步数没涨」，
//! 而那要等到晚上才发现。
//!
//! ## 怎么解
//!
//! 外层套一条「监管线程」，把真正的任务体放进循环里反复执行：
//!
//! ```text
//! supervisor ─┬─> 任务体（跑完/panic）─> 记日志 ─> 等待 ─┐
//!             └<───────────────────────────────────────┘
//! ```
//!
//! 与 cc-bridge 的 `spawn_supervised` 同一个思路，差别在形态：那边是
//! `tauri::async_runtime::spawn` + `JoinHandle.await` 拿 `Result`，这边是
//! `std::thread` + `JoinHandle::join` 拿 `Err(Box<dyn Any>)`。语义完全一致。
//!
//! ## 三条不能省的细节
//!
//! 1. **必须 `join()` 才能拿到 panic**。`spawn` 出去的线程 panic 后如果你不 join，
//!    什么都不会发生——`JoinHandle` 被 drop 就丢了。
//! 2. **重启必须有延迟**。panic 若是确定性的（比如某条配置必然触发），立刻重启会
//!    变成每秒几十次的忙循环，把 CPU 打满、把日志刷爆。指数退避封顶 60 秒。
//! 3. **停机信号要能穿过去**。任务体是阻塞的（Condvar 等待），正常退出靠它自己的
//!    `running` 标志；监管器只负责「意外结束后要不要再来一次」，不去杀线程。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// 监管线程的可停止句柄。
pub struct Supervisor {
    running: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Supervisor {
    /// 请求停止。任务体需自己检查同一个标志才能及时退出等待。
    pub fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
    }

    /// 等监管线程收尾。`stop()` 之后调用；超时由任务体自己的等待粒度决定。
    pub fn join(&mut self) {
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// 启动一个自愈的后台任务。
///
/// `name` 只用于日志。`restart_delay` 是首次重启的等待，之后每次翻倍，封顶 60 秒。
pub fn spawn(
    name: &'static str,
    running: Arc<AtomicBool>,
    body: impl Fn() -> bool + Send + Sync + 'static,
) -> Supervisor {
    // 用 Arc 而不是把闭包 move 进内层线程：内层线程每轮都要新建一次，
    // 而 `Fn` 本身是不可变借用调用，包进 Arc 才能在多轮之间共享同一个闭包。
    let body: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(body);
    // 监管线程持一份克隆，`Supervisor` 自己留一份用于 `stop()`
    let watching = Arc::clone(&running);
    let handle = std::thread::Builder::new()
        .name(format!("supervised-{name}"))
        .spawn(move || {
            let mut delay = Duration::from_millis(500);
            while watching.load(Ordering::SeqCst) {
                // 每轮把调用塞进独立线程，这样 panic 只影响这一轮
                let task = Arc::clone(&body);
                let outcome = std::thread::Builder::new()
                    .name(format!("task-{name}"))
                    .spawn(move || task())
                    .map(|h| h.join());

                match outcome {
                    Ok(Ok(true)) => {
                        // 任务自己说要重启（通常不会走到这里，任务体是死循环）
                        log::warn!("{name} 主动请求重启");
                    }
                    Ok(Ok(false)) => {
                        log::info!("{name} 正常结束");
                        break;
                    }
                    Ok(Err(panic)) => {
                        let msg = panic_message(&panic);
                        log::error!("{name} 崩溃（{}），{}ms 后自愈重启", msg, delay.as_millis());
                        // panic 后回到健康状态的可能性存在（一次性坏数据），
                        // 但连续 panic 必须降频，否则就是忙循环
                        std::thread::sleep(delay);
                        delay = (delay * 2).min(Duration::from_secs(60));
                        continue;
                    }
                    Err(e) => {
                        // 连线程都起不来（资源耗尽），只能记日志并退避
                        log::error!("{name} 无法启动线程：{e}，{}ms 后重试", delay.as_millis());
                        std::thread::sleep(delay);
                        delay = (delay * 2).min(Duration::from_secs(60));
                        continue;
                    }
                }

                // 正常一轮结束后重置退避：稳定运行说明环境已恢复
                delay = Duration::from_millis(500);
            }
            log::info!("{name} 监管线程退出");
        })
        .expect("无法创建监管线程");

    Supervisor {
        running,
        handle: Some(handle),
    }
}

/// panic payload 通常是 `&str` 或 `String`，其它类型只能给个占位。
fn panic_message(payload: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "非字符串 panic".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn panicking_task_is_restarted() {
        // 核心断言：panic 之后监管器必须再来一次，否则调用方永远不知道线程死了
        let ran = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&ran);
        let flag = Arc::new(AtomicBool::new(true));

        let mut sup = spawn("test-panic", Arc::clone(&flag), move || {
            let n = counter.fetch_add(1, Ordering::SeqCst) + 1;
            if n <= 2 {
                panic!("第 {n} 次故意崩");
            }
            // 第三次正常结束，让测试能收尾
            false
        });

        // 等待三次执行（两次 panic + 一次正常）并退出
        for _ in 0..200 {
            if ran.load(Ordering::SeqCst) >= 3 {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        flag.store(false, Ordering::SeqCst);
        sup.join();

        assert!(
            ran.load(Ordering::SeqCst) >= 3,
            "panic 后应被重启：期望至少执行 3 次，实际 {}",
            ran.load(Ordering::SeqCst)
        );
    }

    #[test]
    fn stop_flag_prevents_further_runs() {
        // 停机后不能无限重启，否则托盘「退出」永远退不掉
        let ran = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&ran);
        let flag = Arc::new(AtomicBool::new(true));

        let mut sup = spawn("test-stop", Arc::clone(&flag), move || {
            counter.fetch_add(1, Ordering::SeqCst);
            // 模拟任务体：只在标志还在时继续循环，交给监管器判断重启
            true
        });
        std::thread::sleep(Duration::from_millis(300));
        flag.store(false, Ordering::SeqCst);
        sup.stop();
        sup.join();

        // 停止后计数应冻结
        let frozen = ran.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(ran.load(Ordering::SeqCst), frozen, "停止后不应再执行任务体");
    }

    #[test]
    fn normal_exit_is_not_restarted() {
        let ran = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&ran);
        let flag = Arc::new(AtomicBool::new(true));

        let mut sup = spawn("test-exit", flag, move || {
            counter.fetch_add(1, Ordering::SeqCst);
            false
        });
        sup.join();
        assert_eq!(
            ran.load(Ordering::SeqCst),
            1,
            "返回 false 表示正常结束，不应重启"
        );
    }
}
