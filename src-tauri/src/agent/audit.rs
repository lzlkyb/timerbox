//! 审计：谁在何时通过 AI 发起了什么操作，有没有确认，结果如何。
//!
//! 只追加到数据目录的 `agent-audit.jsonl`。只记工具名、风险、参数摘要和结果，
//! 不记任何凭据；只读查询不审计——它们不改变任何东西。

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Serialize;
use sha2::{Digest, Sha256};

use super::types::{AgentPlan, Risk, TaskCreateArgs};

pub fn data_file(data_dir: &Path) -> PathBuf {
    data_dir.join("agent-audit.jsonl")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Created,
    Confirmed,
    Executed,
    Failed,
    Uncertain,
    Cancelled,
}

impl Event {
    fn id(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Confirmed => "confirmed",
            Self::Executed => "executed",
            Self::Failed => "failed",
            Self::Uncertain => "uncertain",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Record<'a> {
    time: &'a str,
    event: &'static str,
    plan_id: &'a str,
    tool: &'a str,
    risk: Risk,
    /// 参数的摘要：同样的参数得到同样的摘要，能对上「执行的就是确认过的那份」
    args_digest: String,
    summary: &'a str,
    #[serde(skip_serializing_if = "str::is_empty")]
    detail: &'a str,
}

/// 追加一条。审计写不进去不该挡住操作本身，由调用方记日志。
pub fn append(
    data_dir: &Path,
    time: &str,
    event: Event,
    plan: &AgentPlan,
    detail: &str,
) -> std::io::Result<()> {
    let record = Record {
        time,
        event: event.id(),
        plan_id: &plan.id,
        tool: &plan.tool,
        risk: plan.risk,
        args_digest: digest(&plan.args),
        summary: &plan.goal,
        detail,
    };
    let line = serde_json::to_string(&record)?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(data_file(data_dir))?;
    writeln!(file, "{line}")
}

/// 参数摘要：规范化 JSON 的 SHA-256，取前 16 位十六进制。摘要不可逆，对不上原文。
fn digest(args: &TaskCreateArgs) -> String {
    let canonical = serde_json::to_string(args).unwrap_or_default();
    Sha256::digest(canonical.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .take(8)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(id: &str, goal: &str) -> AgentPlan {
        AgentPlan {
            id: id.into(),
            tool: super::super::registry::TASK_CREATE.into(),
            risk: Risk::Write,
            goal: goal.into(),
            target: String::new(),
            location: "本机".into(),
            changes: Vec::new(),
            missing: Vec::new(),
            issues: Vec::new(),
            impact: String::new(),
            args: TaskCreateArgs {
                name: "工作日刷步".into(),
                account_refs: vec!["账号1".into()],
                times: vec!["09:00".into()],
                weekdays: vec![1, 2, 3, 4, 5],
                jitter_mins: None,
                inferred: Vec::new(),
            },
        }
    }

    fn dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("timerbox_audit_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn records_append_in_order_without_arguments_or_secrets() {
        let dir = dir();
        let plan = plan("plan-1", "工作日早上 9 点给主账号刷步");
        append(&dir, "2026-12-19 09:00:00", Event::Created, &plan, "").unwrap();
        append(&dir, "2026-12-19 09:00:05", Event::Executed, &plan, "2 项").unwrap();
        let text = std::fs::read_to_string(data_file(&dir)).unwrap();
        let lines: Vec<serde_json::Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["event"], "created");
        assert_eq!(lines[0]["planId"], "plan-1");
        assert_eq!(lines[0]["tool"], "task.create");
        assert_eq!(lines[0]["risk"], "write");
        assert_eq!(lines[0]["argsDigest"].as_str().unwrap().len(), 16);
        assert!(lines[0].get("detail").is_none(), "空的原因不占字段");
        assert_eq!(lines[1]["event"], "executed");
        assert_eq!(lines[1]["detail"], "2 项");
        // 同样的参数摘要相同；参数本身不进审计
        assert_eq!(lines[0]["argsDigest"], lines[1]["argsDigest"]);
        assert!(!text.contains("09:00\""), "审计里只记摘要，不记参数原文");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn digest_changes_with_any_argument() {
        let base = plan("p", "g").args;
        let same = plan("p", "另一个目标").args;
        assert_eq!(digest(&base), digest(&same), "摘要只看参数，不看目标描述");
        let mut other = base.clone();
        other.times = vec!["10:00".into()];
        assert_ne!(digest(&base), digest(&other));
    }
}
