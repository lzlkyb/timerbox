//! 审计：谁在何时通过 AI 发起了什么操作，有没有确认，结果如何。
//!
//! 只追加到数据目录的 `agent-audit.jsonl`。只记工具名、风险、参数摘要和结果，
//! 不记任何凭据；只读查询不审计——它们不改变任何东西。

use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::types::{AgentPlan, Risk};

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

#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditEntry {
    pub time: String,
    pub event: String,
    pub tool: String,
    pub risk: Risk,
    pub summary: String,
    #[serde(default)]
    pub detail: String,
}

/// 最近的 AI 写操作摘要。只返回展示白名单字段，不回传参数或其摘要。
pub fn list(data_dir: &Path, limit: usize) -> Vec<AuditEntry> {
    let path = data_file(data_dir);
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let Ok(end) = file.seek(SeekFrom::End(0)) else {
        return Vec::new();
    };
    let start = end.saturating_sub(128 * 1024);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut tail = Vec::new();
    if file.read_to_end(&mut tail).is_err() {
        return Vec::new();
    }
    // start 可以落在中文 UTF-8 字符中间。丢弃第一个不完整的 JSONL 行，
    // 再把剩余字节按 UTF-8 解码，避免整个审计列表因为半个字符读失败而变空。
    let bytes = if start > 0 {
        let newline = tail.iter().position(|byte| *byte == b'\n');
        let Some(newline) = newline else {
            return Vec::new();
        };
        &tail[newline + 1..]
    } else {
        &tail[..]
    };
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Vec::new();
    };
    let mut lines = text.lines().collect::<Vec<_>>();
    let count = limit.clamp(1, 100);
    let from = lines.len().saturating_sub(count);
    lines.drain(..from);
    lines
        .into_iter()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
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
/// `summary` 是给以后翻记录的人看的一句「当时想做什么」，长数字和邮箱先打码：
/// 审计文件会留在磁盘上，不该带着完整手机号。
pub fn append(
    data_dir: &Path,
    time: &str,
    event: Event,
    plan: &AgentPlan,
    detail: &str,
) -> std::io::Result<()> {
    let summary = mask(plan.goal.trim());
    let detail = mask(detail);
    let record = Record {
        time,
        event: event.id(),
        plan_id: &plan.id,
        tool: &plan.tool,
        risk: plan.risk,
        args_digest: digest(&plan.args),
        summary: &summary,
        detail: &detail,
    };
    let line = serde_json::to_string(&record)?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(data_file(data_dir))?;
    writeln!(file, "{line}")?;
    drop(file);
    prune(data_dir);
    Ok(())
}

/// 审计最多留这么多条，超出时只留最近的这么多条的一半：审计是为了能查，
/// 不是为了攒满磁盘。
const MAX_RECORDS: usize = 2000;
const KEEP_RECORDS: usize = 1000;

/// 条数超了就把旧的一半去掉。读不出来就跳过：审计不该因为整理失败挡住操作。
fn prune(data_dir: &Path) {
    let path = data_file(data_dir);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= MAX_RECORDS {
        return;
    }
    let kept = lines[lines.len() - KEEP_RECORDS..].join("\n");
    let temp = path.with_extension("jsonl.tmp");
    if std::fs::write(&temp, format!("{kept}\n")).is_ok() {
        let _ = std::fs::rename(&temp, &path);
    }
}

/// 长数字（手机号、单号）和邮箱打码。只留能认出「是哪个」的部分。
pub fn mask(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        // 邮箱：连续的地址字符里带 @
        if chars[i].is_ascii_alphanumeric() {
            let mut end = i;
            while end < chars.len()
                && (chars[end].is_ascii_alphanumeric()
                    || matches!(chars[end], '@' | '.' | '_' | '+' | '-'))
            {
                end += 1;
            }
            let word: String = chars[i..end].iter().collect();
            if let Some((name, domain)) = word.split_once('@') {
                let head: String = name.chars().take(1).collect();
                out.push_str(&format!("{head}***@{domain}"));
            } else if word.chars().filter(|c| c.is_ascii_digit()).count() >= 6 {
                // 长数字：只留前 3 位
                let head: String = word.chars().take(3).collect();
                out.push_str(&format!("{head}****"));
            } else {
                out.push_str(&word);
            }
            i = end;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    if out.chars().count() > 60 {
        let mut clipped: String = out.chars().take(60).collect();
        clipped.push('…');
        return clipped;
    }
    out
}

/// 参数摘要：规范化 JSON 的 SHA-256，取前 16 位十六进制。摘要不可逆，对不上原文。
fn digest(args: &Value) -> String {
    let canonical = serde_json::to_string(args).unwrap_or_default();
    Sha256::digest(canonical.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .take(8)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::types::TaskCreateArgs;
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
            args: serde_json::to_value(TaskCreateArgs {
                name: "工作日刷步".into(),
                account_refs: vec!["账号1".into()],
                times: vec!["09:00".into()],
                weekdays: vec![1, 2, 3, 4, 5],
                jitter_mins: None,
                inferred: Vec::new(),
            })
            .unwrap(),
            confirmation_step: 0,
            editable: None,
            expires_at: None,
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
        other["times"] = serde_json::json!(["10:00"]);
        assert_ne!(digest(&base), digest(&other));
    }

    /// 审计留一句话就够，不该留完整手机号和邮箱。
    #[test]
    fn summaries_lose_phone_numbers_and_mailboxes() {
        assert_eq!(
            mask("给 13800138000 创建刷步任务"),
            "给 138**** 创建刷步任务"
        );
        assert_eq!(mask("alice@example.com 的账号"), "a***@example.com 的账号");
        assert_eq!(mask("每天 9 点刷步"), "每天 9 点刷步");
        assert_eq!(mask("订单 20261219000123"), "订单 202****");
        assert_eq!(mask(&"很长的目标".repeat(30)).chars().count(), 61);
    }

    /// 条数超过上限时只保留最近的，不让审计文件无限长。
    #[test]
    fn audit_file_stops_growing() {
        let dir = dir();
        let plan = plan("p", "刷步");
        for n in 0..(MAX_RECORDS + 50) {
            append(&dir, "2026-12-19 09:00:00", Event::Created, &plan, "").unwrap();
            let _ = n;
        }
        let text = std::fs::read_to_string(data_file(&dir)).unwrap();
        // 整理是追加时顺手做的：可能比上限多一点，但不会再一路涨下去
        assert!(
            text.lines().count() < MAX_RECORDS,
            "{}",
            text.lines().count()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn list_skips_a_partial_utf8_line_at_the_tail_boundary() {
        let dir = dir();
        let huge = serde_json::json!({
            "time": "2026-12-19 09:00:00",
            "event": "created",
            "tool": "task.create",
            "risk": "write",
            "summary": "刷步",
            "detail": "中文摘要".repeat(40_000)
        });
        let last = serde_json::json!({
            "time": "2026-12-19 09:00:01",
            "event": "executed",
            "tool": "task.create",
            "risk": "write",
            "summary": "刷步",
            "detail": "最后一条"
        });
        std::fs::write(
            data_file(&dir),
            format!(
                "{}\n{}\n",
                serde_json::to_string(&huge).unwrap(),
                serde_json::to_string(&last).unwrap()
            ),
        )
        .unwrap();

        let rows = list(&dir, 10);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].event, "executed");
        assert_eq!(rows[0].detail, "最后一条");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
