//! 运行结果 → 通知。把执行器的结论翻译成人话，交给通知队列。
//!
//! 去重键 = 任务 + 结论 + 业务日：同一个任务今天失败十次，用户只收到一条。
//! 成功类是 info，只有勾了「成功也通知」的渠道才发；需要人工处理的永远是告警。

use sqlx::SqlitePool;

use crate::crypto::Keyring;
use crate::executor::Job;
use crate::models::TenantId;
use crate::notify;

pub async fn after_run(pool: &SqlitePool, keys: &Keyring, job: &Job, outcome: &str) {
    let task = &job.task_local_id;
    let (level, title, body) = match outcome {
        "checked-in" => (
            "info",
            format!("签到成功：{task}"),
            "云端已按计划完成签到。".to_string(),
        ),
        "already-checked-in" => (
            "info",
            format!("今天已签到：{task}"),
            "站点显示今天已经签过，云端没有重复提交。".to_string(),
        ),
        "needs-auth" => (
            "alert",
            format!("需要重新授权：{task}"),
            "云端执行时发现站点凭据失效或已被撤销。请打开桌面端，重新开启这个任务的云端执行。"
                .to_string(),
        ),
        "uncertain" => (
            "alert",
            format!("结果待核实：{task}"),
            "提交后没有拿到可信回执。为避免重复提交，云端已经停手，请到站点确认今天的签到状态。"
                .to_string(),
        ),
        _ => (
            "alert",
            format!("云端执行失败：{task}"),
            job.detail.chars().take(200).collect::<String>(),
        ),
    };
    let dedup = format!("{task}:{outcome}:{}", job.business_day);
    if let Err(e) = notify::enqueue(
        pool,
        keys,
        TenantId(job.tenant_id),
        level,
        &dedup,
        &title,
        &body,
    )
    .await
    {
        tracing::warn!("通知排队失败: {e:#}");
    }
}
