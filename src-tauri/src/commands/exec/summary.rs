use super::*;

/// 统一执行入口的返回：调度器据此决定是否安排失败重试。
#[derive(Debug, Clone, Copy, Serialize)]
pub struct RunSummary {
    pub total: usize,
    pub success: usize,
    pub failed: usize,
    /// 本轮失败能不能重试。由任务类型自己判定，调度器不替它做决定：
    /// 刷步是「全部失败」，签到只有「提交之前的临时故障」。
    pub retryable: bool,
    /// 站点限流时要求的最短重试间隔（秒）。重试至少要等这么久。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_after: Option<i64>,
}

impl RunSummary {
    pub fn empty() -> Self {
        Self {
            total: 0,
            success: 0,
            failed: 0,
            retryable: false,
            retry_after: None,
        }
    }
}

/// 一次触发的完整结果：统计数字之外，还说明「触发后有没有真的跑」。
///
/// `skip_reason` 只在执行层主动跳过、没有写日志时才有值（安装更新中、任务刚被删、
/// 账号或授权不满足等）。调用方（例如 AI 管家的 `task.run` 核对）据此把「被跳过及
/// 原因」如实说清楚，而不是当作「没有读到执行记录」。
pub struct TriggerOutcome {
    pub summary: RunSummary,
    pub skip_reason: Option<String>,
}

impl TriggerOutcome {
    pub fn skipped(reason: impl Into<String>) -> Self {
        Self {
            summary: RunSummary::empty(),
            skip_reason: Some(reason.into()),
        }
    }

    pub fn finished(summary: RunSummary) -> Self {
        Self {
            summary,
            skip_reason: None,
        }
    }
}

/// 一次运行的产物：日志记录、状态栏快照、通知文案与后续动作。
pub(super) struct RunOutcome {
    pub(super) record: RunRecord,
    pub(super) last: LastRun,
    pub(super) retryable: bool,
    /// 站点限流时要求的最短重试间隔（秒）
    pub(super) retry_after: Option<i64>,
    /// 授权类问题：暂停依赖该授权的任务，并把原因通知出去
    pub(super) pause_for: Option<(String, String)>,
}

pub(super) fn to_outcome(
    task: &TaskConfig,
    trigger: &str,
    result: CheckinResult,
    connection: Option<&str>,
) -> RunOutcome {
    let last = LastRun {
        time: runner::beijing_now(),
        trigger: trigger.to_string(),
        task_id: task.id.clone(),
        task_name: task.name.clone(),
        results: Vec::new(),
        success: result.success(),
        failed: result.failed(),
        checkin: Some(result.clone()),
    };
    let record = run_log::make_checkin_record(&task.id, &task.name, trigger, &result);
    let pause_for = connection
        .filter(|_| result.outcome.pauses_task())
        .map(|id| (id.to_string(), result.outcome.message()));
    RunOutcome {
        retryable: result.outcome.is_retryable()
            || matches!(result.outcome, CheckinOutcome::Deferred { .. }),
        retry_after: result.retry_after,
        record,
        last,
        pause_for,
    }
}
