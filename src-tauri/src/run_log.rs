//! 执行日志：最近 N 条运行记录，JSON 明文落盘（不含密码/token）。
//! 每次运行通过 Tauri event 推给前端实时刷新。
//!
//! 记录带任务 id 与任务名：多任务后同一天会有刷步、签到交错执行，
//! 只有时间戳的话根本分不清哪条是哪个任务。

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

use crate::checkin::CheckinResult;
use crate::runner::AccountResult;

const MAX_LOGS: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunRecord {
    pub id: String,
    pub time: String,
    pub trigger: String,
    /// 任务 id；v1 的旧日志没有这个字段，读进来为空
    #[serde(default)]
    pub task_id: String,
    /// 任务名（执行当时的快照，任务改名后旧日志仍显示当时的名字）
    #[serde(default)]
    pub task_name: String,
    pub results: Vec<AccountResult>,
    pub success: usize,
    pub failed: usize,
    /// 站点签到的结果（站点、脱敏账号、业务日、核验结论）。
    /// 刷步记录与加签到之前的旧日志没有这个字段。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkin: Option<CheckinResult>,
}

pub fn data_file(data_dir: &Path) -> PathBuf {
    data_dir.join("run_log.json")
}

pub fn load(data_dir: &Path) -> Vec<RunRecord> {
    let raw = match fs::read(data_file(data_dir)) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    serde_json::from_slice(&raw).unwrap_or_default()
}

pub fn append(data_dir: &Path, record: RunRecord) -> Result<()> {
    let mut records = load(data_dir);
    records.insert(0, record);
    records.truncate(MAX_LOGS);
    let json = serde_json::to_vec_pretty(&records)?;
    crate::atomic::write(&data_file(data_dir), &json)?;
    Ok(())
}

pub fn clear(data_dir: &Path) -> Result<()> {
    crate::atomic::write(&data_file(data_dir), b"[]")?;
    Ok(())
}

pub fn make_record(
    task_id: &str,
    task_name: &str,
    trigger: &str,
    results: Vec<AccountResult>,
) -> RunRecord {
    let success = results.iter().filter(|r| r.success).count();
    let failed = results.len() - success;
    RunRecord {
        id: uuid::Uuid::new_v4().to_string(),
        time: crate::runner::beijing_now(),
        trigger: trigger.to_string(),
        task_id: task_id.to_string(),
        task_name: task_name.to_string(),
        results,
        success,
        failed,
        checkin: None,
    }
}

/// 站点签到记录：没有逐账号的结果列表，结论都在 `result` 里。
pub fn make_checkin_record(
    task_id: &str,
    task_name: &str,
    trigger: &str,
    result: &CheckinResult,
) -> RunRecord {
    RunRecord {
        id: uuid::Uuid::new_v4().to_string(),
        time: crate::runner::beijing_now(),
        trigger: trigger.to_string(),
        task_id: task_id.to_string(),
        task_name: task_name.to_string(),
        results: Vec::new(),
        success: result.success(),
        failed: result.failed(),
        checkin: Some(result.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checkin::{CheckinOutcome, CheckinResult};

    fn result(outcome: CheckinOutcome) -> CheckinResult {
        CheckinResult {
            site: "AgentRouter".into(),
            template_id: "agentrouter.daily-login".into(),
            template_version: 1,
            adapter_version: "browser-v1".into(),
            login_method: "github".into(),
            account: "ghi***jklm".into(),
            business_day: "2026-12-11".into(),
            outcome,
            elapsed_ms: 1234,
        }
    }

    fn tmp() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("timerbox_runlog_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// 加签到之前的日志文件（没有 checkin 字段）必须照常读出来。
    #[test]
    fn pre_checkin_logs_still_load() {
        let dir = tmp();
        fs::write(
            data_file(&dir),
            r#"[{"id":"a1","time":"2026-12-10 08:30:01","trigger":"定时","task_id":"zepp-step",
                "task_name":"刷步","results":[],"success":2,"failed":0},
               {"id":"a0","time":"2026-12-09 08:30:01","trigger":"定时","results":[],"success":1,"failed":1}]"#,
        )
        .unwrap();
        let logs = load(&dir);
        assert_eq!(logs.len(), 2);
        assert!(logs.iter().all(|r| r.checkin.is_none()));
        assert_eq!(logs[0].task_id, "zepp-step");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 刷步与签到的记录写进同一份日志，读回后各自保持原样。
    #[test]
    fn checkin_and_step_records_coexist() {
        let dir = tmp();
        let step = make_record(
            "zepp-step",
            "刷步",
            "定时",
            vec![AccountResult {
                user: "a***b.c".into(),
                success: true,
                step: Some(100),
                cloud_step: Some(100),
                device: "d".into(),
                message: "ok".into(),
                elapsed_ms: 1,
                from_cache: false,
            }],
        );
        let checkin = make_checkin_record(
            "site-checkin",
            "AgentRouter 签到",
            "手动",
            &result(CheckinOutcome::CheckedIn {
                receipt: "checked_in=true".into(),
            }),
        );
        append(&dir, step).unwrap();
        append(&dir, checkin).unwrap();

        let logs = load(&dir);
        assert_eq!(logs.len(), 2);
        let (c, s) = (&logs[0], &logs[1]);
        assert_eq!(c.success, 1);
        assert!(c.results.is_empty());
        assert_eq!(c.checkin.as_ref().unwrap().site, "AgentRouter");
        assert_eq!(c.checkin.as_ref().unwrap().account, "ghi***jklm");
        assert!(s.checkin.is_none());
        assert_eq!(s.results.len(), 1);

        // 落盘的刷步记录不带 checkin 字段，旧版本照样能读
        let raw = fs::read_to_string(data_file(&dir)).unwrap();
        assert!(!raw.contains("\"checkin\": null"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn record_counts_follow_the_outcome() {
        let ok = make_checkin_record(
            "t",
            "n",
            "手动",
            &result(CheckinOutcome::CheckedIn {
                receipt: String::new(),
            }),
        );
        assert_eq!((ok.success, ok.failed), (1, 0));
        let pending = make_checkin_record(
            "t",
            "n",
            "手动",
            &result(CheckinOutcome::Unconfirmed {
                detail: String::new(),
            }),
        );
        assert_eq!(
            (pending.success, pending.failed),
            (0, 0),
            "待确认既不算成功也不算失败"
        );
        let lost = make_checkin_record(
            "t",
            "n",
            "手动",
            &result(CheckinOutcome::NeedsVerification {
                detail: String::new(),
            }),
        );
        assert_eq!((lost.success, lost.failed), (0, 1), "待核实需要用户注意");
    }
}
