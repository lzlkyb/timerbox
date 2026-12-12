use super::*;

/// 本轮到点的目标。
pub(super) struct Due {
    task_id: String,
    kind: Kind,
    /// 配置里写的时间点（HH:MM），用于写 marker
    slot_label: String,
    /// 本轮所属的计划实例；重试沿用排它时的那个实例
    slot_ts: Option<i64>,
    fire_ts: i64,
}

/// 调度主循环。返回 `true` 表示「意外结束、请求重启」，`false` 表示收到停机信号。
///
/// **等待状态全部是局部变量**（`booted` / `grace_pending` / `catch_up`），所以每次
/// panic 重启都是干净的重新开始：启动缓冲重走一遍、补跑判定重算。代价是可能重复
/// 触发一次同任务的补跑，但 `marker` 与补跑簿记双重去重能挡住绝大多数情况，
/// 而「少跑一次」的代价比「多跑一次」大得多。
pub(super) fn run_loop(
    app: &AppHandle,
    sched: &Arc<SchedulerState>,
    data_dir: &std::path::Path,
) -> bool {
    let booted = Instant::now();
    let mut grace_pending = true;
    // 补跑只在启动之后做一轮（见 `CatchUp`）
    let mut catch_up = CatchUp::new();

    loop {
        if !sched.running.load(Ordering::SeqCst) {
            return false;
        }

        // 0) 启动缓冲：让窗口和网络栈先就绪，也避免「刚跑完就重启」立刻重复执行
        if grace_pending {
            let left = STARTUP_GRACE_SECS.saturating_sub(booted.elapsed().as_secs());
            if left > 0 {
                let g = lock(sched);
                let (_g, _) = sched
                    .cv
                    .wait_timeout(g, Duration::from_secs(left))
                    .unwrap_or_else(|e| e.into_inner());
                continue;
            }
            grace_pending = false;
        }

        let now = Local::now();
        let today = now.format("%Y-%m-%d").to_string();

        // 1) 补跑：逐个任务检查「今天有已过去的点，而该任务今天一次都没自动跑过」。
        //    只在启动之后做；这一轮查完就收工。
        if catch_up.open {
            let found = {
                let book = marker::load(data_dir);
                let c = lock(sched);
                c.tracks.iter().find_map(|t| {
                    let id = &t.seed.task_id;
                    catch_up
                        .pending(id, &today)
                        .then(|| catch_up_slot(&t.seed.times, &t.seed.weekdays, &book.get(id), now))
                        .flatten()
                        .map(|slot| (id.clone(), slot))
                })
            };
            match found {
                Some((task_id, slot)) => {
                    catch_up.record(&task_id, &today);
                    log::info!("补跑任务 {task_id}，时间点 {slot}");
                    // 补跑属于「那个已经过去的执行点」，所以带上它的计划实例
                    let slot_ts = slot_ts_of_day(&slot, now);
                    let plan = slot_ts.map(|slot_ts| PlanInstance { slot_ts });
                    let summary = crate::commands::trigger_task_with(app, &task_id, "补跑", plan);
                    // 只要真的跑了账号就记标记（含失败），否则失败后会反复补跑打云端
                    if summary.total > 0 {
                        marker::mark(data_dir, &task_id, &today, &slot);
                        schedule_retry(
                            sched,
                            &task_id,
                            summary.retryable,
                            slot_ts,
                            summary.retry_after,
                        );
                    }
                    clear_plan(sched, &task_id);
                    continue;
                }
                None => catch_up.close(),
            }
        }

        // 2) 为每条轨道排定计划（计划稳定保存，不每轮重掷抖动）并取最早的一个
        let due = {
            let mut c = lock(sched);
            // **已排定的计划不能重算**。`plan_next` 只找严格晚于 now 的点，
            // 一旦某轮提前返回（Condvar 虚假唤醒、系统休眠、应用状态未就绪），
            // 该执行点就变成「已过期」，重算会直接跳过它，当天永久丢失 ——
            // 表现为「定时任务没跑」。见 plan_pending_tracks 的守卫测试。
            plan_pending_tracks(&mut c.tracks, now);

            let mut best: Option<Due> = None;
            for t in c.tracks.iter() {
                let id = t.seed.task_id.clone();
                // 定时点
                if let Some(p) = t.plan {
                    let label = Local
                        .timestamp_opt(p.slot_ts, 0)
                        .single()
                        .map(|d| d.format("%H:%M").to_string())
                        .unwrap_or_default();
                    let cand = Due {
                        task_id: id.clone(),
                        kind: Kind::Slot,
                        slot_label: label,
                        slot_ts: Some(p.slot_ts),
                        fire_ts: p.fire_ts,
                    };
                    if best.as_ref().is_none_or(|b| cand.fire_ts < b.fire_ts) {
                        best = Some(cand);
                    }
                }
                // 重试点：沿用排它时的那个计划实例
                if let Some(r) = t.retry_at {
                    let cand = Due {
                        task_id: id,
                        kind: Kind::Retry,
                        slot_label: String::new(),
                        slot_ts: t.retry_slot,
                        fire_ts: r,
                    };
                    if best.as_ref().is_none_or(|b| cand.fire_ts < b.fire_ts) {
                        best = Some(cand);
                    }
                }
            }
            best
        };

        let Some(due) = due else {
            // 没有任何任务或都没配时间点：短暂等待后在下一轮重新读取配置
            let g = lock(sched);
            let (mut g, _) = sched
                .cv
                .wait_timeout(g, Duration::from_secs(60))
                .unwrap_or_else(|e| e.into_inner());
            if g.wake {
                g.wake = false;
            }
            continue;
        };

        let wait_secs = (due.fire_ts - Local::now().timestamp()).max(1) as u64;
        log::debug!("等待 {wait_secs} 秒后执行任务 {}", due.task_id);

        // 可中断等待：配置变更或停止会立即唤醒。
        // 已经到点（或已过期）就不要等了 —— 否则 wait_secs 被 clamp 成 1，
        // 会在「到点」与「下一轮」之间每秒空转一次。
        let due_now = Local::now().timestamp() >= due.fire_ts;
        if !due_now {
            let g = lock(sched);
            let (mut g, _) = sched
                .cv
                .wait_timeout(g, Duration::from_secs(wait_secs))
                .unwrap_or_else(|e| e.into_inner());
            if g.wake {
                g.wake = false;
                // 配置变了：计划已在 `update_tracks` 里处理（时间表没变的轨道保留原计划）。
                // 不在这里重做补跑判定 —— 补跑只属于启动，见 `CatchUp`。
                continue;
            }
        }

        if !sched.running.load(Ordering::SeqCst) {
            return false;
        }
        // Condvar 允许虚假唤醒、系统休眠也会让等待提前返回；只有真的到点才触发。
        // 注意这里是 `continue` 而不是丢弃计划：`t.plan` 保留着，下一轮仍会瞄准同一个
        // 执行点，不会像以前那样被 `plan_next` 悄悄换成一个更晚的点。
        if Local::now().timestamp() < due.fire_ts {
            continue;
        }
        if app.try_state::<crate::app_state::AppState>().is_none() {
            log::warn!("应用状态尚未就绪，跳过本次执行");
            continue;
        }

        let trigger = match due.kind {
            Kind::Retry => {
                lock(sched).tracks.iter_mut().for_each(|t| {
                    if t.seed.task_id == due.task_id {
                        t.retry_at = None;
                    }
                });
                "重试"
            }
            Kind::Slot => "定时",
        };
        log::info!("触发任务 {}（{}）", due.task_id, trigger);
        let plan = due.slot_ts.map(|slot_ts| PlanInstance { slot_ts });
        let summary = crate::commands::trigger_task_with(app, &due.task_id, trigger, plan);
        if due.kind == Kind::Slot && summary.total > 0 {
            let fired = Local::now().format("%Y-%m-%d").to_string();
            marker::mark(data_dir, &due.task_id, &fired, &due.slot_label);
        }
        schedule_retry(
            sched,
            &due.task_id,
            summary.retryable,
            due.slot_ts,
            summary.retry_after,
        );
        clear_plan(sched, &due.task_id);
    }
}
