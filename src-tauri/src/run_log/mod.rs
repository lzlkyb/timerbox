//! 执行日志：最近 N 条运行记录，JSON 明文落盘（不含密码/token）。
//! 每次运行通过 Tauri event 推给前端实时刷新。
//!
//! 记录带任务 id 与任务名：多任务后同一天会有刷步、签到交错执行，
//! 只有时间戳的话根本分不清哪条是哪个任务。

use anyhow::Result;
use chrono::TimeZone;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::checkin::{CheckinOutcome, CheckinResult};
use crate::config::{AppConfig, TaskConfig, TaskSpec};
use crate::runner::AccountResult;

const MAX_LOGS: usize = 200;

/// 写者互斥：`write_batch` 是「读旧文件 → 合并 → 原子写」，两个线程同时进会
/// 丢掉其中一个的整批记录。原来靠调用方各自持锁（执行持 `run_lock`、云端拉取
/// 用 `try_acquire`），锁下沉到函数内部，新加写入方不用记得约定。
static WRITE_LOCK: Mutex<()> = Mutex::new(());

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding_id: Option<String>,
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
    append_all(data_dir, [record])
}

/// 一次记下多条，按给出的顺序（旧的在前）排在日志最前面。整批一次落盘。
pub fn append_all(data_dir: &Path, batch: impl IntoIterator<Item = RunRecord>) -> Result<()> {
    write_batch(data_dir, batch, false).map(|_| ())
}

/// [`append_all`] 的「不重复」版本，给云端执行的记录用：id 已经在日志里的跳过。
///
/// 云端记录的 id 取自服务器那边的运行 id，所以同一条记录认得出来。记已经写进日志、
/// 而游标没能保存（磁盘满、写到一半退出）时，下一轮会把同一段重新读出来 —— 靠 id
/// 认出「这条记过」，不会在日志里出现两遍。返回新记下的条数。
pub fn append_new(data_dir: &Path, batch: impl IntoIterator<Item = RunRecord>) -> Result<usize> {
    write_batch(data_dir, batch, true)
}

fn write_batch(
    data_dir: &Path,
    batch: impl IntoIterator<Item = RunRecord>,
    skip_known: bool,
) -> Result<usize> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut records = load(data_dir);
    let mut added = 0;
    for record in batch {
        if skip_known && records.iter().any(|r| r.id == record.id) {
            continue;
        }
        records.insert(0, record);
        added += 1;
    }
    if added == 0 {
        return Ok(0);
    }
    records.truncate(MAX_LOGS);
    let json = serde_json::to_vec_pretty(&records)?;
    crate::atomic::write(&data_file(data_dir), &json)?;
    Ok(added)
}

pub fn clear(data_dir: &Path) -> Result<()> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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
    // 按规则跳过（已达单日上限、最小间隔等）不是失败，不该让任务看起来像失败
    let failed = results.iter().filter(|r| !r.success && !r.skipped).count();
    RunRecord {
        id: uuid::Uuid::new_v4().to_string(),
        time: crate::runner::beijing_now(),
        trigger: trigger.to_string(),
        task_id: task_id.to_string(),
        task_name: task_name.to_string(),
        connection_id: None,
        binding_id: None,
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
        connection_id: None,
        binding_id: None,
        results: Vec::new(),
        success: result.success(),
        failed: result.failed(),
        checkin: Some(result.clone()),
    }
}

/// 云端执行的记录在日志里标的触发方式。
pub const CLOUD_TRIGGER: &str = "云端";

/// 云端给的结论。服务器只认这几个值；别的一律当「不认识」处理，不猜。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CloudVerdict {
    CheckedIn,
    Already,
    NeedsAuth,
    Failed,
    Uncertain,
    Unknown,
}

fn cloud_verdict(outcome: &str) -> CloudVerdict {
    match outcome {
        "checked-in" => CloudVerdict::CheckedIn,
        "already-checked-in" => CloudVerdict::Already,
        "needs-auth" => CloudVerdict::NeedsAuth,
        "failed" => CloudVerdict::Failed,
        "uncertain" => CloudVerdict::Uncertain,
        _ => CloudVerdict::Unknown,
    }
}

/// 云端的一条签到结论换成桌面端已有的说法：与本地执行用同一套标签与色调。
fn cloud_checkin_outcome(outcome: &str) -> CheckinOutcome {
    match cloud_verdict(outcome) {
        CloudVerdict::CheckedIn => CheckinOutcome::CheckedIn {
            receipt: "由云端按计划执行，站点返回签到成功".into(),
        },
        CloudVerdict::Already => CheckinOutcome::AlreadyCheckedIn {
            evidence: "云端回查：今天已签到".into(),
        },
        CloudVerdict::NeedsAuth => CheckinOutcome::NeedsAuth {
            reason: "云端执行时站点登录已失效。请重新授权站点账号，再关闭后重新开启「由云端执行」"
                .into(),
        },
        // 云端的「失败」多半是站点没接这次签到（拒绝、限流重试用尽、站点被暂停）
        CloudVerdict::Failed => CheckinOutcome::SiteRejected {
            detail: "云端执行失败，具体原因见云端网页".into(),
        },
        CloudVerdict::Uncertain => CheckinOutcome::NeedsVerification {
            detail: "云端提交后没有拿到明确回执，没有重复提交，请到站点核对".into(),
        },
        CloudVerdict::Unknown => CheckinOutcome::Unconfirmed {
            detail: format!("云端返回了不认识的结果（{outcome}），请到云端网页查看"),
        },
    }
}

/// 刷步记录里那一行写谁：跟本地执行一致，用任务绑定的那个账号的脱敏名。
fn zepp_label(cfg: &AppConfig, task: &TaskConfig) -> String {
    if let TaskSpec::ZeppStep { account_id, .. } = &task.spec
        && let Some(account) = cfg.accounts.iter().find(|a| a.id == account_id.trim())
    {
        return crate::config::mask_user(&account.user);
    }
    "Zepp 账号".into()
}

/// 云端执行的一条结果，换成运行日志里的条目，结论用桌面端已有的说法。
///
/// 仅接收本设备仍托付给云端的任务。旧服务器没有读数时照常显示结论。
pub fn make_cloud_record(cfg: &AppConfig, run: &serde_json::Value) -> Option<RunRecord> {
    let task = cfg
        .tasks
        .iter()
        .find(|t| t.cloud && t.id == run["task_local_id"].as_str().unwrap_or_default())?;
    let outcome = run["outcome"].as_str().unwrap_or_default();
    let at = run["created_at"].as_i64().filter(|at| *at > 0)?;
    let when = chrono::Local.timestamp_opt(at, 0).single()?;
    let values = &run["readings"];
    let account = values["account"].as_str().filter(|s| !s.is_empty());
    let day = run["business_day"]
        .as_str()
        .filter(|s| chrono::NaiveDate::parse_from_str(s, "%F").is_ok())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            // 旧服务未返回业务日。后台签到沿用站点的北京时间，其他任务按设备日期显示。
            if matches!(task.spec, TaskSpec::DailyCheckin { .. }) {
                when.with_timezone(&chrono::FixedOffset::east_opt(8 * 3600).unwrap())
                    .format("%F")
                    .to_string()
            } else {
                when.format("%F").to_string()
            }
        });
    let mut record = RunRecord {
        // id 跟着服务器那边的运行 id 走：同一条记录重新读出来时认得出「已经记过」
        id: format!("cloud-{}", run["id"].as_str().filter(|id| !id.is_empty())?),
        time: when.format("%Y-%m-%d %H:%M:%S").to_string(),
        trigger: CLOUD_TRIGGER.into(),
        task_id: task.id.clone(),
        task_name: task.name.clone(),
        // 补拉可能发生在换绑后，不能用当前绑定代号给历史云端回执补签。
        connection_id: None,
        binding_id: None,
        results: Vec::new(),
        success: 0,
        failed: 0,
        checkin: None,
    };
    match &task.spec {
        TaskSpec::DailyCheckin { site } => {
            let result = crate::commands::daily_result(
                *site,
                account.unwrap_or(&task.name),
                day,
                if site.is_agent() && outcome == "uncertain" {
                    CheckinOutcome::NeedsVerification {
                        detail: crate::daily::agent::PENDING.into(),
                    }
                } else {
                    cloud_checkin_outcome(outcome)
                },
                0,
                "cloud",
            );
            record.success = result.success();
            record.failed = result.failed();
            record.checkin = Some(result);
        }
        TaskSpec::ManualCheckin { .. } => return None,
        TaskSpec::ZeppStep { .. } => {
            let (success, message) = match cloud_verdict(outcome) {
                CloudVerdict::CheckedIn => (true, "云端执行成功".to_string()),
                CloudVerdict::Already => (true, "云端回查：今天已经处理过".to_string()),
                CloudVerdict::NeedsAuth => (
                    false,
                    "需要重新授权：云端登录 Zepp 被拒绝。请更新账号密码，再关闭后重新开启「由云端执行」"
                        .to_string(),
                ),
                CloudVerdict::Failed => (false, "云端执行失败，具体原因见云端网页".to_string()),
                CloudVerdict::Uncertain => (
                    false,
                    "结果待核实：云端写入后没有拿到明确的回读，请打开 Zepp Life 核对当天的步数"
                        .to_string(),
                ),
                CloudVerdict::Unknown => {
                    (false, format!("执行结果未知（{outcome}），请到云端网页查看"))
                }
            };
            record.results.push(AccountResult {
                user: account.map(str::to_owned).unwrap_or_else(|| {
                    if values.is_object() {
                        "Zepp 账号".into()
                    } else {
                        zepp_label(cfg, task)
                    }
                }),
                success,
                step: values["step"].as_u64().and_then(|n| u32::try_from(n).ok()),
                cloud_step: values["steps"].as_u64(),
                reading: serde_json::from_value(values["reading"].clone()).ok(),
                device: "云端".into(),
                message,
                elapsed_ms: 0,
                from_cache: false,
                skipped: false,
            });
            record.success = usize::from(success);
            record.failed = usize::from(!success);
        }
        TaskSpec::SiteCheckin {
            template,
            connection,
        } => {
            let tpl = crate::checkin::template::resolve(cfg, template);
            let conn = cfg.site_connections.iter().find(|c| c.id == *connection);
            let result = CheckinResult {
                site: tpl
                    .as_ref()
                    .map(|t| t.label.clone())
                    .unwrap_or_else(|| template.clone()),
                template_id: template.clone(),
                template_version: tpl.as_ref().map_or(0, |t| t.version),
                adapter_version: "cloud".into(),
                login_method: conn.map(|c| c.login_method.clone()).unwrap_or_default(),
                account: account.map(str::to_owned).unwrap_or_else(|| {
                    if values.is_object() {
                        "站点账号".into()
                    } else {
                        conn.map(|c| c.account_label.clone()).unwrap_or_default()
                    }
                }),
                business_day: day,
                outcome: cloud_checkin_outcome(outcome),
                elapsed_ms: 0,
                balance: Default::default(),
                retry_after: None,
            };
            record.success = result.success();
            record.failed = result.failed();
            record.checkin = Some(result);
        }
    }
    if let Some(checkin) = record.checkin.as_mut() {
        // 旧云端仅保留执行后的 quota，不能把它当成奖励。
        checkin.balance = serde_json::from_value(values["balance"].clone()).unwrap_or_else(|_| {
            crate::readings::BalanceReading {
                after: serde_json::from_value(values.clone()).ok(),
                ..Default::default()
            }
        });
        if outcome != "checked-in" {
            checkin.balance.reward = None;
            checkin.balance.delayed = false;
        }
    }
    Some(record)
}

#[cfg(test)]
mod tests;
