//! 签到结果：UI、日志、通知、调度器共用这一份。
//!
//! 结果分两类信息：[`CheckinOutcome`] 是核验结论，[`CheckinResult`] 再带上
//! 「哪个站点、哪个脱敏账号、哪一版模板」。把结论做成枚举而不是字符串，
//! 是为了调度器能按结论分支重试 —— 「可重试」「待授权」「待核实」的处理完全不同，
//! 旧刷步那套「全失败就重试」的判断对它们都是错的。

use serde::{Deserialize, Serialize};

/// 核验结论。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "kebab-case")]
pub enum CheckinOutcome {
    /// 本次拿到了站点的签到回执。
    CheckedIn {
        receipt: String,
    },
    /// 用户确认已手动完成。该结论是自我报告，不是站点回执。
    UserConfirmed {
        detail: String,
    },
    /// 到点后提醒用户手动签到。
    UserActionRequired {
        detail: String,
    },
    Deferred {
        detail: String,
    },
    /// 站点明确表示当天已签到。
    AlreadyCheckedIn {
        evidence: String,
    },
    /// 登录或动作完成了，但站点没有给出签到证据。
    Unconfirmed {
        detail: String,
    },
    /// 去重后没有提交（同一计划实例或同一业务日已处理过）。
    Skipped {
        reason: String,
    },
    /// 提交之后没有拿到回执，也无法回查。不重复提交，留给人工核对。
    NeedsVerification {
        detail: String,
    },
    /// 授权失效、需要验证码或 MFA、登录账号与绑定不一致。
    NeedsAuth {
        reason: String,
    },
    /// 站点拒绝、模板失效、导航越界、执行器不可用。终止本次运行。
    /// 只用于**提交之前**的确定性失败：站点那边什么都没收到。
    SiteRejected {
        detail: String,
    },
    /// 动作已经发出，站点明确拒绝了（签到接口返回失败、登录回调报错）。
    ///
    /// 与 [`Self::SiteRejected`] 的区别在**时机**：那是提交之前的失败，这里是站点
    /// 收到了、给了否定的回答。再提交一次只会得到同样的拒绝，还多一次可疑的
    /// 自动化操作 —— 所以落定业务日，只通知人。
    Refused {
        detail: String,
    },
    /// 提交之前的临时故障，可以安全重做。
    Retryable {
        detail: String,
    },
}

impl CheckinOutcome {
    /// 给用户看的短结论。
    pub fn label(&self) -> &'static str {
        match self {
            Self::CheckedIn { .. } => "签到成功",
            Self::UserConfirmed { .. } => "用户确认完成",
            Self::UserActionRequired { .. } => "待手动签到",
            Self::Deferred { .. } => "已延后",
            Self::AlreadyCheckedIn { .. } => "已签到",
            Self::Unconfirmed { .. } => "签到待确认",
            Self::Skipped { .. } => "已跳过",
            Self::NeedsVerification { .. } => "结果待核实",
            Self::NeedsAuth { .. } => "需要重新授权",
            Self::SiteRejected { .. } => "站点异常",
            Self::Refused { .. } => "站点拒绝",
            Self::Retryable { .. } => "失败，稍后重试",
        }
    }

    /// 结论里携带的原因或证据。
    pub fn detail(&self) -> &str {
        match self {
            Self::CheckedIn { receipt }
            | Self::Deferred { detail: receipt }
            | Self::UserConfirmed { detail: receipt }
            | Self::UserActionRequired { detail: receipt }
            | Self::AlreadyCheckedIn { evidence: receipt }
            | Self::Unconfirmed { detail: receipt }
            | Self::Skipped { reason: receipt }
            | Self::NeedsVerification { detail: receipt }
            | Self::NeedsAuth { reason: receipt }
            | Self::SiteRejected { detail: receipt }
            | Self::Refused { detail: receipt }
            | Self::Retryable { detail: receipt } => receipt,
        }
    }

    /// 日志、通知、状态栏用的整句。
    pub fn message(&self) -> String {
        format!("{} · {}", self.label(), self.detail())
    }

    /// 计入「成功」的结论。
    pub fn is_success(&self) -> bool {
        matches!(self, Self::CheckedIn { .. } | Self::AlreadyCheckedIn { .. })
    }

    /// 计入「失败」的结论：需要用户注意，会弹通知。
    pub fn is_failure(&self) -> bool {
        matches!(
            self,
            Self::NeedsVerification { .. }
                | Self::NeedsAuth { .. }
                | Self::SiteRejected { .. }
                | Self::Refused { .. }
                | Self::Retryable { .. }
        )
    }

    /// 只有提交之前的临时故障可以重试。
    ///
    /// 其余都不重试，原因各不相同：
    /// - 待授权：重试只会再撞一次登录页，先让人重新授权；
    /// - 待核实：登录已经发出去了，再做一次等于重复提交；
    /// - 站点拒绝：站点已经给过否定的回答，再提交一次只会得到同样的结果；
    /// - 站点异常：确定性的问题，重试结果一样。
    pub fn is_retryable(&self) -> bool {
        matches!(self, Self::Retryable { .. })
    }

    /// 是否应暂停任务并通知用户重新授权。
    pub fn pauses_task(&self) -> bool {
        matches!(self, Self::NeedsAuth { .. })
    }

    /// 这一天的提交是否已经落定（之后的触发都应跳过）。
    ///
    /// 「待确认」也算落定：站点对同一天的重复登录只会给出同样的回答，
    /// 再登录一次既拿不到新证据，也平添一次可疑的自动化登录。
    /// 「站点拒绝」同样落定：动作已经发出去了，站点给的是否定的回答。
    /// 只有「站点异常」和「可重试」发生在提交**之前**，站点那边什么都没做，不落定。
    pub fn settles_day(&self) -> bool {
        !matches!(
            self,
            Self::SiteRejected { .. }
                | Self::Retryable { .. }
                | Self::Deferred { .. }
                | Self::UserActionRequired { .. }
        )
    }
}

/// 站点额度：用户对象里的余额，连同站点的换算比例。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Balance {
    /// 余额，站点自己的额度单位
    pub quota: u64,
    /// 多少额度单位等于 1 美元
    pub per_unit: u64,
}

impl Balance {
    /// 折成美元。换算比例为 0 时折不了。
    pub fn dollars(&self) -> Option<f64> {
        (self.per_unit > 0).then(|| self.quota as f64 / self.per_unit as f64)
    }
}

/// 这次运行读到的站点额度：签到前、签到后。读不到的那一头就没有。
///
/// 只记站点原样报的数，不去推「这次拿了多少」：站点偶尔会把余额显示成 0
/// （官网自己都把它列进常见问题），拿两次读数相减会得出耸人听闻的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BalanceReading {
    pub before: Option<Balance>,
    pub after: Option<Balance>,
}

/// 一次签到执行的完整结果。不含任何凭据：账号只有脱敏标签。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckinResult {
    pub site: String,
    pub template_id: String,
    pub template_version: u32,
    pub adapter_version: String,
    pub login_method: String,
    /// 脱敏账号
    pub account: String,
    /// 业务日（任务计划日，YYYY-MM-DD）
    pub business_day: String,
    pub outcome: CheckinOutcome,
    pub elapsed_ms: u64,
    /// 签到前后的站点额度。模板声明了怎么读、而且这次读到了才有。
    #[serde(default)]
    pub balance: BalanceReading,
    /// 站点限流时在 `Retry-After` 里要求的间隔（秒），重试至少要等这么久。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after: Option<i64>,
}

impl CheckinResult {
    pub fn success(&self) -> usize {
        usize::from(self.outcome.is_success())
    }

    pub fn failed(&self) -> usize {
        usize::from(self.outcome.is_failure())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Vec<CheckinOutcome> {
        vec![
            CheckinOutcome::CheckedIn {
                receipt: "r".into(),
            },
            CheckinOutcome::Deferred { detail: "d".into() },
            CheckinOutcome::UserConfirmed { detail: "d".into() },
            CheckinOutcome::UserActionRequired { detail: "d".into() },
            CheckinOutcome::AlreadyCheckedIn {
                evidence: "e".into(),
            },
            CheckinOutcome::Unconfirmed { detail: "d".into() },
            CheckinOutcome::Skipped { reason: "r".into() },
            CheckinOutcome::NeedsVerification { detail: "d".into() },
            CheckinOutcome::NeedsAuth { reason: "r".into() },
            CheckinOutcome::SiteRejected { detail: "d".into() },
            CheckinOutcome::Refused { detail: "d".into() },
            CheckinOutcome::Retryable { detail: "d".into() },
        ]
    }

    /// 三种分支各自落在一类里，且互不重叠：
    /// 成功 / 需要注意（弹通知）/ 既不算成功也不失败的中间态。
    #[test]
    fn outcomes_partition_into_success_failure_and_neutral() {
        for o in all() {
            assert!(
                !(o.is_success() && o.is_failure()),
                "{} 不能既成功又失败",
                o.label()
            );
        }
        let success: Vec<_> = all()
            .iter()
            .filter(|o| o.is_success())
            .map(|o| o.label())
            .collect();
        let failed: Vec<_> = all()
            .iter()
            .filter(|o| o.is_failure())
            .map(|o| o.label())
            .collect();
        assert_eq!(success, ["签到成功", "已签到"]);
        assert_eq!(
            failed,
            [
                "结果待核实",
                "需要重新授权",
                "站点异常",
                "站点拒绝",
                "失败，稍后重试"
            ]
        );
    }

    /// 只有提交前的临时故障可重试；待授权、待核实与站点拒绝绝不能排回队列。
    #[test]
    fn only_pre_submit_transient_failure_is_retryable() {
        let retryable: Vec<_> = all()
            .iter()
            .filter(|o| o.is_retryable())
            .map(|o| o.label())
            .collect();
        assert_eq!(retryable, ["失败，稍后重试"]);
    }

    #[test]
    fn only_auth_problems_pause_the_task() {
        let pausing: Vec<_> = all()
            .iter()
            .filter(|o| o.pauses_task())
            .map(|o| o.label())
            .collect();
        assert_eq!(pausing, ["需要重新授权"]);
    }

    /// 提交之前失败的两种结论不落定业务日；其余都落定（含「待确认」与「站点拒绝」）。
    #[test]
    fn only_pre_submit_failures_leave_the_day_open() {
        let open: Vec<_> = all()
            .iter()
            .filter(|o| !o.settles_day())
            .map(|o| o.label())
            .collect();
        assert_eq!(open, ["已延后", "待手动签到", "站点异常", "失败，稍后重试"]);
    }

    /// 「站点拒绝」是提交之后才发生的：站点已经给过否定的回答，这一天不能再提交，
    /// 也不该排回重试队列 —— 否则下一个时间点又会把同一个动作发一遍。
    #[test]
    fn a_site_refusal_settles_the_day_and_is_never_retried() {
        let o = CheckinOutcome::Refused {
            detail: "签到被站点拒绝：今日名额已满".into(),
        };
        assert!(o.settles_day(), "提交之后被拒要落定，否则会重复提交");
        assert!(!o.is_retryable());
        assert!(!o.pauses_task(), "今天被拒不代表授权出了问题");
        assert!(o.is_failure(), "要让人知道");
        assert_eq!(o.message(), "站点拒绝 · 签到被站点拒绝：今日名额已满");
    }

    #[test]
    fn outcome_roundtrips_with_tagged_code() {
        // 日志落盘用的是这个形状：code 写错会让重启后整份日志读不回来
        let o = CheckinOutcome::CheckedIn {
            receipt: "checked_in=true".into(),
        };
        let json = serde_json::to_string(&o).unwrap();
        assert!(json.contains("\"code\":\"checked-in\""));
        assert_eq!(serde_json::from_str::<CheckinOutcome>(&json).unwrap(), o);
    }

    #[test]
    fn message_combines_label_and_detail() {
        let o = CheckinOutcome::NeedsAuth {
            reason: "GitHub 会话已过期".into(),
        };
        assert_eq!(o.message(), "需要重新授权 · GitHub 会话已过期");
    }

    /// 额度换算按站点自己的比例来；比例为 0 的坏数据折不出美元。
    #[test]
    fn balance_is_converted_with_the_site_rate() {
        // AgentRouter 的公开配置：50 万额度单位等于 1 美元
        let b = Balance {
            quota: 12_500_000,
            per_unit: 500_000,
        };
        assert_eq!(b.dollars(), Some(25.0));
        assert_eq!(
            Balance {
                quota: 1,
                per_unit: 0
            }
            .dollars(),
            None
        );
    }

    /// 旧运行记录没有余额与重试间隔字段：读不回来会让整份日志打不开。
    #[test]
    fn a_result_without_the_new_fields_still_loads() {
        let json = r#"{"site":"AgentRouter","template_id":"agentrouter.daily-login","template_version":1,
            "adapter_version":"browser-v1","login_method":"github","account":"ab***cd",
            "business_day":"2026-12-12","outcome":{"code":"checked-in","receipt":"r"},"elapsed_ms":10}"#;
        let r: CheckinResult = serde_json::from_str(json).expect("旧记录应能读回");
        assert_eq!(r.balance, BalanceReading::default());
        assert_eq!(r.retry_after, None);
    }
}
