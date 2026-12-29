use super::*;

/// 「立即执行全部」是一次用户主动触发的执行，但没有针对单个任务的二次确认入口，
/// 所以最小间隔照常生效（被拦时跳过并记日志）。
fn trigger_one(app: &AppHandle, task_id: &str, trigger: &str) -> RunSummary {
    trigger_task_with(app, task_id, trigger, None, false)
}

/// 执行所有「可运行」的任务。托盘「立即执行全部」与界面的「全部执行一次」用。
///
/// 同一时刻只排一次：托盘菜单连点几下、或界面和托盘各点一次，不该让所有任务
/// 跑上好几遍。两次触发之间的执行本来就被 `run_lock` 排成先后，拦下的只是重复。
pub fn trigger_all(app: &AppHandle, trigger: &str) -> RunSummary {
    trigger_selection(app, trigger, None)
}

pub fn batch_ids(cfg: &AppConfig, approved: Option<&[String]>) -> Vec<String> {
    cfg.tasks
        .iter()
        .filter(|t| {
            // 预览和确认之间可能收到其他设备的修改，不能顺带执行刚启用的任务。
            approved.is_none_or(|ids| ids.contains(&t.id))
                && !cfg.handoffs.get(&t.id).is_some_and(|h| h.pending)
                // is_schedulable 已包含刷步任务绑定账号可用、站点授权有效等条件
                && crate::app_state::is_schedulable(cfg, t)
        })
        .map(|t| t.id.clone())
        .collect()
}

pub fn trigger_selection(
    app: &AppHandle,
    trigger: &str,
    approved: Option<&[String]>,
) -> RunSummary {
    let state = app.state::<AppState>();
    if state
        .running_all
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        log::info!("「执行全部」已在进行，忽略这次触发（{trigger}）");
        return RunSummary::empty();
    }
    let _once = RunAllGuard(&state, app);

    let ids: Vec<String> = {
        let cfg = state
            .config
            .lock()
            .map(|c| c.clone())
            .unwrap_or_else(|e| e.into_inner().clone());
        batch_ids(&cfg, approved)
    };

    let mut total = RunSummary::empty();
    for id in ids {
        let s = trigger_one(app, &id, trigger);
        total.total += s.total;
        total.success += s.success;
        total.failed += s.failed;
    }
    total
}

/// 「执行全部」的占位守卫：离开作用域（含 panic 展开）时放行下一次。
pub(super) struct RunAllGuard<'a>(&'a AppState, &'a AppHandle);

impl Drop for RunAllGuard<'_> {
    fn drop(&mut self) {
        self.0.running_all.store(false, Ordering::SeqCst);
        refresh_mac_status(self.1);
    }
}

/// 「下次执行」那一栏的文字：时间表上最早的那一次。
///
/// 时间表空着时说明原因 —— 启用着的任务都由云端执行，还是真的没设时间
/// （见 [`crate::app_state::idle_label`]）。
pub fn next_run_text(state: &AppState) -> String {
    match state.sched.next_run_ts() {
        Some(ts) => scheduler::next_run_label(Some(ts)),
        // 配置锁只在这一句里拿着，读完即放：下面还要拿别的锁，不叠着拿
        None => {
            crate::app_state::idle_label(&state.config.lock().unwrap_or_else(|e| e.into_inner()))
                .to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmed_batch_never_includes_newly_enabled_or_cloud_tasks() {
        let mut cfg = AppConfig::with_step_fixture();
        cfg.accounts.push(config::Account {
            id: "acc-demo".into(),
            user: "demo".into(),
            password: "pw".into(),
            enabled: true,
        });
        if let config::TaskSpec::ZeppStep { account_id, .. } = &mut cfg.tasks[0].spec {
            *account_id = "acc-demo".into();
        }
        let approved = batch_ids(&cfg, None);
        assert_eq!(approved.len(), 1);
        let mut another = cfg.tasks[0].clone();
        another.id = "new".into();
        cfg.tasks.push(another);
        assert_eq!(batch_ids(&cfg, Some(&approved)), approved);
        cfg.tasks[0].cloud = true;
        assert!(batch_ids(&cfg, Some(&approved)).is_empty());
        cfg.accounts[0].enabled = false;
        assert!(batch_ids(&cfg, None).is_empty());
    }
}
