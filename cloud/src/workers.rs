//! 监督后台循环。进度只由实际工作推进，独立定时器不能代替成功的调度轮次。
use crate::{executor, notify, retention, state::AppState};
use serde::Serialize;
use std::{
    fmt::Write,
    future::Future,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{sync::watch, task::JoinSet};

#[derive(Clone, Copy)]
pub(crate) enum Worker {
    Scheduler,
    Notify,
    Retention,
    Billing,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkerSnapshot {
    pub name: &'static str,
    pub up: bool,
    pub restarts: u64,
    pub errors: u64,
    pub last_poll_seconds: Option<u64>,
}
use Worker::*;
const ALL: [Worker; 4] = [Scheduler, Notify, Retention, Billing];
const STALE: Duration = Duration::from_secs(55);

impl Worker {
    fn name(self) -> &'static str {
        match self {
            Scheduler => "scheduler",
            Notify => "notify",
            Retention => "retention",
            Billing => "billing",
        }
    }
}

#[derive(Default)]
struct Status {
    // 清理成功后有六小时计划休眠，到期后才开始计算停滞时间。
    expected: Option<Instant>,
    last_poll: Option<Instant>,
    failed_since: Option<Instant>,
    restarts: u64,
    errors: u64,
}

impl Status {
    fn healthy(&self, now: Instant) -> bool {
        self.expected
            .is_some_and(|at| now.saturating_duration_since(at) < STALE)
            && self
                .failed_since
                .is_none_or(|at| now.saturating_duration_since(at) < STALE)
    }
}

#[derive(Default)]
pub struct Workers {
    status: [Mutex<Status>; 4],
    stop: watch::Sender<bool>,
}

impl Workers {
    pub fn snapshot(&self) -> Vec<WorkerSnapshot> {
        let now = Instant::now();
        ALL.into_iter()
            .map(|worker| {
                let status = self.status(worker);
                WorkerSnapshot {
                    name: worker.name(),
                    up: !self.stopping() && status.healthy(now),
                    restarts: status.restarts,
                    errors: status.errors,
                    last_poll_seconds: status
                        .last_poll
                        .map(|at| now.saturating_duration_since(at).as_secs()),
                }
            })
            .collect()
    }

    fn status(&self, worker: Worker) -> std::sync::MutexGuard<'_, Status> {
        self.status[worker as usize]
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn progress(&self, worker: Worker) {
        self.status(worker).expected = Some(Instant::now());
    }

    pub(crate) fn record(&self, worker: Worker, ok: bool) {
        let mut s = self.status(worker);
        let now = Instant::now();
        // 轮次返回错误时循环仍在工作。保留失败状态供告警，避免重启打断在途作业。
        s.last_poll = Some(now);
        if ok {
            s.failed_since = None;
            s.expected = Some(if matches!(worker, Retention) {
                now + Duration::from_secs(retention::CLEANUP_INTERVAL_SECS)
            } else {
                now
            });
        } else {
            s.errors += 1;
            s.failed_since.get_or_insert(now);
        }
    }

    pub(crate) fn healthy(&self) -> bool {
        !self.stopping()
            && ALL
                .into_iter()
                .all(|w| self.status(w).healthy(Instant::now()))
    }

    pub(crate) fn append_metrics(&self, out: &mut String) {
        let now = Instant::now();
        for worker in ALL {
            let name = worker.name();
            let s = self.status(worker);
            let up = u8::from(!self.stopping() && s.healthy(now));
            let _ = writeln!(out, "timerbox_worker_up{{worker=\"{name}\"}} {up}");
            let _ = writeln!(
                out,
                "timerbox_worker_restarts_total{{worker=\"{name}\"}} {}",
                s.restarts
            );
            let _ = writeln!(
                out,
                "timerbox_worker_errors_total{{worker=\"{name}\"}} {}",
                s.errors
            );
        }
    }

    pub fn stop(&self) {
        self.stop.send_replace(true);
    }
    pub(crate) fn stopping(&self) -> bool {
        *self.stop.borrow()
    }
    pub async fn shutdown(&self) {
        let mut rx = self.stop.subscribe();
        let _ = rx.wait_for(|stop| *stop).await;
    }

    async fn supervise<F: Future<Output = ()> + Send + 'static>(
        &self,
        worker: Worker,
        start: impl Fn() -> F,
    ) {
        let mut backoff = 1;
        while !self.stopping() {
            let started = Instant::now();
            let mut task = JoinSet::new();
            task.spawn(start());
            let reason = loop {
                tokio::select! {
                    result = task.join_next() => break if matches!(result,Some(Ok(()))) { "returned" } else { "panic" },
                    _ = tokio::time::sleep(Duration::from_secs(5)), if matches!(worker, Scheduler) => {
                        // 通知可能正在等待外部 SMTP 确认，不能仅凭超时再投一次。
                        if self.stopping() { continue; }
                        let last = self.status(worker).last_poll.unwrap_or(started);
                        if last.elapsed() >= Duration::from_secs(90) {
                            // 先确认旧循环退出，再启动下一份。已领取作业沿用原有租约回收。
                            task.shutdown().await;
                            break "stalled";
                        }
                    }
                }
            };
            if self.stopping() {
                return;
            }
            if started.elapsed() >= Duration::from_secs(300) {
                backoff = 1;
            }
            {
                let mut s = self.status(worker);
                s.expected = None;
                s.last_poll = None;
                s.restarts += 1;
            }
            tracing::error!(
                worker = worker.name(),
                reason,
                backoff,
                "后台循环退出，等待重启"
            );
            tokio::select! {
                _ = self.shutdown() => return,
                _ = tokio::time::sleep(Duration::from_secs(backoff)) => {}
            }
            backoff = (backoff * 2).min(60);
        }
    }
}

pub async fn run(state: Arc<AppState>) {
    let workers = &state.workers;
    tokio::join!(
        workers.supervise(Scheduler, || executor::run_forever(state.clone())),
        workers.supervise(Notify, || notify::run_forever(state.clone())),
        workers.supervise(Retention, || retention::run_forever(state.clone())),
        workers.supervise(Billing, || crate::web_billing::run_forever(state.clone())),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn detects_silence_and_continuous_errors_without_flagging_scheduled_sleep() {
        let workers = Workers::default();
        for worker in ALL {
            workers.record(worker, true);
        }
        let later = Instant::now() + STALE;
        assert!(workers.status(Retention).healthy(later));
        assert!(!workers.status(Notify).healthy(later));
        workers.record(Scheduler, false);
        assert!(workers.healthy());
        workers.status(Scheduler).failed_since = Some(Instant::now() - STALE);
        workers.progress(Scheduler);
        assert!(!workers.healthy());
        workers.record(Scheduler, true);
        assert!(workers.healthy());
    }

    #[tokio::test]
    async fn panic_and_unexpected_return_restart_but_shutdown_does_not() {
        let workers = Arc::new(Workers::default());
        let count = AtomicUsize::new(0);
        let run = workers.supervise(Notify, || {
            let attempt = count.fetch_add(1, Ordering::SeqCst);
            let w = workers.clone();
            async move {
                match attempt {
                    0 => panic!("故障注入"),
                    1 => (),
                    _ => w.stop(),
                }
            }
        });
        tokio::time::timeout(Duration::from_secs(10), run)
            .await
            .unwrap();
        assert_eq!(count.into_inner(), 3);
        assert_eq!(workers.status(Notify).restarts, 2);
    }

    #[tokio::test]
    async fn stalled_scheduler_is_dropped_before_replacement() {
        let workers = Arc::new(Workers::default());
        let lock = Arc::new(tokio::sync::Mutex::new(()));
        let run = workers.supervise(Scheduler, || {
            let w = workers.clone();
            let lock = lock.clone();
            async move {
                let _guard = lock.try_lock().expect("新旧调度器不能重叠");
                if w.status(Scheduler).restarts == 0 {
                    w.status(Scheduler).last_poll = Some(Instant::now() - Duration::from_secs(91));
                    std::future::pending::<()>().await;
                } else {
                    w.stop();
                }
            }
        });
        tokio::time::timeout(Duration::from_secs(15), run)
            .await
            .unwrap();
        assert_eq!(workers.status(Scheduler).restarts, 1);
    }
}
