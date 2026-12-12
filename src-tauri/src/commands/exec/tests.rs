use super::*;

/// 时间表空着时「下次执行」怎么说：启用着的任务全由云端执行，不等于没设时间。
#[test]
fn an_empty_local_schedule_says_when_the_cloud_runs_it_instead() {
    let dir = std::env::temp_dir().join(format!("timerbox_nextrun_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();

    let local = AppState::new(dir.clone(), AppConfig::default());
    assert!(
        next_run_text(&local).contains('（'),
        "有本地任务：是倒计时，如「08:30（10小时5分后）」"
    );

    let mut cfg = AppConfig::default();
    cfg.tasks[0].cloud = true;
    let delegated = AppState::new(dir.clone(), cfg);
    assert_eq!(next_run_text(&delegated), "由云端按计划执行");

    let _ = std::fs::remove_dir_all(&dir);
}
