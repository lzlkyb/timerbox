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
    /// 云端连接、同步和授权问题；系统事件没有任务结果行。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_event: Option<CloudSystemEvent>,
    /// 站点签到的结果（站点、脱敏账号、业务日、核验结论）。
    /// 刷步记录与加签到之前的旧日志没有这个字段。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkin: Option<CheckinResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudSystemEvent {
    pub level: String,
    pub category: String,
    pub detail: String,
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

/// 记录云端系统问题，与任务回执分开保存，避免误算执行成功/失败次数。
pub fn append_cloud_event(data_dir: &Path, category: &str, detail: &str) -> Result<()> {
    let time = crate::runner::beijing_now();
    append(
        data_dir,
        RunRecord {
            id: format!("cloud-event-{}", uuid::Uuid::new_v4()),
            time,
            trigger: "云端系统".into(),
            task_id: String::new(),
            task_name: "云端系统事件".into(),
            connection_id: None,
            binding_id: None,
            results: Vec::new(),
            success: 0,
            failed: 1,
            system_event: Some(CloudSystemEvent {
                level: if category.ends_with("恢复") {
                    "info"
                } else {
                    "error"
                }
                .into(),
                category: category.chars().take(80).collect(),
                detail: detail.chars().take(500).collect(),
            }),
            checkin: None,
        },
    )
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
        system_event: None,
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
        system_event: None,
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
    Skipped,
    Unknown,
}

fn cloud_verdict(outcome: &str) -> CloudVerdict {
    match outcome {
        "checked-in" => CloudVerdict::CheckedIn,
        "already-checked-in" => CloudVerdict::Already,
        "needs-auth" => CloudVerdict::NeedsAuth,
        "failed" => CloudVerdict::Failed,
        "uncertain" => CloudVerdict::Uncertain,
        "skipped" => CloudVerdict::Skipped,
        _ => CloudVerdict::Unknown,
    }
}

/// 云端这次执行的真实原因（`runs.detail`）。旧云端不返回这个字段，读出来为空。
fn cloud_detail(run: &serde_json::Value) -> &str {
    run["detail"].as_str().map(str::trim).unwrap_or_default()
}

/// 云端 `detail` 有时自带与调用方前缀相同的开头（如「结果待核实，…」），
/// 拼进同一条消息前把重复的开头去掉，免得读成「结果待核实：结果待核实，…」。
fn strip_repeated<'a>(detail: &'a str, prefix: &str) -> &'a str {
    detail
        .strip_prefix(prefix)
        .map(|rest| rest.trim_start_matches(['：', ':', '，', ',', '。', ' ']))
        .filter(|rest| !rest.is_empty())
        .unwrap_or(detail)
}

/// 云端的一条签到结论换成桌面端已有的说法：与本地执行用同一套标签与色调。
///
/// `detail` 是服务端给的这次执行的原因；旧云端没有这个字段，退回通用说明。
fn cloud_checkin_outcome(outcome: &str, detail: &str) -> CheckinOutcome {
    match cloud_verdict(outcome) {
        CloudVerdict::CheckedIn => CheckinOutcome::CheckedIn {
            receipt: "由云端按计划执行，站点返回签到成功".into(),
        },
        CloudVerdict::Already => CheckinOutcome::AlreadyCheckedIn {
            evidence: "云端回查：今天已签到".into(),
        },
        CloudVerdict::NeedsAuth => CheckinOutcome::NeedsAuth {
            reason: format!(
                "{}。请重新授权站点账号，再关闭后重新开启「由云端执行」",
                if detail.is_empty() {
                    "云端执行时站点登录已失效"
                } else {
                    detail
                }
            ),
        },
        // 云端的「失败」多半是站点没接这次签到（拒绝、限流重试用尽、站点被暂停）
        CloudVerdict::Failed => CheckinOutcome::SiteRejected {
            detail: if detail.is_empty() {
                "云端执行失败，具体原因见云端网页".into()
            } else {
                format!("云端执行失败：{detail}")
            },
        },
        CloudVerdict::Uncertain => CheckinOutcome::NeedsVerification {
            detail: if detail.is_empty() {
                "云端提交后没有拿到明确回执，没有重复提交，请到站点核对".into()
            } else {
                format!("{detail}（云端提交后没有拿到明确回执，没有重复提交，请到站点核对）")
            },
        },
        // 按任务规则跳过（已达单日上限、今日目标已达成、最小间隔未到）：不算失败，不打扰用户
        CloudVerdict::Skipped => CheckinOutcome::Skipped {
            reason: if detail.is_empty() {
                "云端按任务规则跳过".into()
            } else {
                detail.to_string()
            },
        },
        CloudVerdict::Unknown => CheckinOutcome::Unconfirmed {
            detail: if detail.is_empty() {
                format!("云端返回了不认识的结果（{outcome}），请更新桌面端后重试")
            } else {
                format!("云端返回了不认识的结果（{outcome}）：{detail}")
            },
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
/// 切回本机后也接收能确认执行时绑定的签到回执。
pub fn make_cloud_record(cfg: &AppConfig, run: &serde_json::Value) -> Option<RunRecord> {
    build_cloud_record(cfg, run, true)
}

/// `only_delegated` 为 false 时也接受已经切回本地的任务：历史回填要改写的是
/// 过去由云端跑的记录，任务后来切回本地了，那条旧记录照样该换成真实原因。
fn build_cloud_record(
    cfg: &AppConfig,
    run: &serde_json::Value,
    only_delegated: bool,
) -> Option<RunRecord> {
    let task_id = run["task_local_id"].as_str()?;
    let task = cfg.tasks.iter().find(|t| t.id == task_id)?;
    let values = &run["readings"];
    let receipt_account_key = match task.spec {
        TaskSpec::DailyCheckin { site } if site.is_workbuddy() => values["receipt_account_key"]
            .as_str()
            .filter(|key| {
                key.split_once(':').is_some_and(|(prefix, digest)| {
                    prefix == site.id()
                        && digest.len() == 64
                        && digest
                            .bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                })
            })
            .map(str::to_owned),
        _ => None,
    };
    // 补拉可能发生在换绑后，只能使用执行时记录的绑定编号。
    let binding_id = match task.spec {
        TaskSpec::DailyCheckin { .. } => values["binding_id"]
            .as_str()
            .and_then(|s| uuid::Uuid::parse_str(s).ok())
            .map(|id| id.to_string()),
        _ => None,
    };
    if only_delegated && !task.cloud && receipt_account_key.is_none() && binding_id.is_none() {
        return None;
    }
    let outcome = run["outcome"].as_str().unwrap_or_default();
    let reason = cloud_detail(run);
    let at = run["created_at"].as_i64().filter(|at| *at > 0)?;
    let when = chrono::Local.timestamp_opt(at, 0).single()?;
    // 新云端在顶层带 account（账号标签），旧云端只有 readings.account，两处都认。
    let account = values["account"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| run["account"].as_str().filter(|s| !s.is_empty()));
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
        connection_id: None,
        binding_id,
        results: Vec::new(),
        success: 0,
        failed: 0,
        system_event: None,
        checkin: None,
    };
    match &task.spec {
        TaskSpec::DailyCheckin { site } => {
            let mut result = crate::commands::daily_result(
                *site,
                account.unwrap_or(&task.name),
                day,
                if site.is_agent() && outcome == "uncertain" {
                    CheckinOutcome::NeedsVerification {
                        detail: crate::daily::agent::PENDING.into(),
                    }
                } else {
                    cloud_checkin_outcome(outcome, reason)
                },
                0,
                "cloud",
            );
            result.receipt_account_key = receipt_account_key;
            record.success = result.success();
            record.failed = result.failed();
            record.checkin = Some(result);
        }
        TaskSpec::ManualCheckin { .. } => return None,
        TaskSpec::ZeppStep { .. } => {
            // (成功, 跳过, 原因)。跳过按任务规则（已达上限、目标已达成、最小间隔未到）：
            // 既不算成功也不算失败，与本地执行的 AccountResult.skipped 同一口径。
            let (success, skipped, message) = match cloud_verdict(outcome) {
                CloudVerdict::CheckedIn => (
                    true,
                    false,
                    if reason.is_empty() {
                        "云端执行成功".to_string()
                    } else {
                        format!("云端执行成功：{reason}")
                    },
                ),
                CloudVerdict::Already => (
                    true,
                    false,
                    if reason.is_empty() {
                        "云端回查：今天已经处理过".to_string()
                    } else {
                        format!("云端回查：今天已经处理过（{reason}）")
                    },
                ),
                CloudVerdict::NeedsAuth => (
                    false,
                    false,
                    format!(
                        "需要重新授权：{}。请更新账号密码，再关闭后重新开启「由云端执行」",
                        if reason.is_empty() {
                            "云端登录 Zepp 被拒绝"
                        } else {
                            reason
                        }
                    ),
                ),
                CloudVerdict::Failed => (
                    false,
                    false,
                    if reason.is_empty() {
                        "云端执行失败，具体原因见云端网页".to_string()
                    } else {
                        format!("云端执行失败：{reason}")
                    },
                ),
                CloudVerdict::Uncertain => (
                    false,
                    false,
                    if reason.is_empty() {
                        "结果待核实：云端写入后没有拿到明确的回读，请打开 Zepp Life 核对当天的步数"
                            .to_string()
                    } else {
                        format!(
                            "结果待核实：{}。请打开 Zepp Life 核对当天的步数",
                            strip_repeated(reason, "结果待核实")
                        )
                    },
                ),
                CloudVerdict::Skipped => (
                    false,
                    true,
                    format!(
                        "已跳过：{}",
                        if reason.is_empty() {
                            "云端按任务规则跳过"
                        } else {
                            reason
                        }
                    ),
                ),
                CloudVerdict::Unknown => (
                    false,
                    false,
                    if reason.is_empty() {
                        format!("执行结果未知（{outcome}），请更新桌面端后重试")
                    } else {
                        format!("执行结果未知（{outcome}）：{reason}")
                    },
                ),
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
                skipped,
            });
            record.success = usize::from(success);
            record.failed = usize::from(!success && !skipped);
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
                outcome: cloud_checkin_outcome(outcome, reason),
                elapsed_ms: 0,
                balance: Default::default(),
                receipt_account_key: None,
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
        // 魔搭已签到的金额来自当日账单，不能按其他站点的活动配置丢弃。
        let ledger = outcome == "already-checked-in"
            && checkin.template_id == "modelscope-checkin"
            && checkin
                .balance
                .reward
                .as_ref()
                .is_some_and(|r| r.unit == crate::readings::Unit::Magicube);
        if outcome != "checked-in" && !ledger {
            checkin.balance.reward = None;
            checkin.balance.delayed = false;
        }
    }
    Some(record)
}

/// 旧云端只给结论不给原因时，桌面端落进日志的套话。升级后补拉服务端的 `detail`，
/// 只改写这些旧记录；其它记录（包括已经是真实原因的）一条不动。
fn is_legacy_boilerplate(record: &RunRecord) -> bool {
    if let Some(checkin) = record.checkin.as_ref() {
        return matches!(
            checkin.outcome.detail(),
            "云端执行失败，具体原因见云端网页"
                | "云端提交后没有拿到明确回执，没有重复提交，请到站点核对"
                | "云端执行时站点登录已失效。请重新授权站点账号，再关闭后重新开启「由云端执行」"
        ) || checkin.outcome.detail().contains("请到云端网页查看");
    }
    record.results.iter().any(|r| {
        let m = r.message.as_str();
        matches!(
            m,
            "云端执行失败，具体原因见云端网页"
                | "需要重新授权：云端登录 Zepp 被拒绝。请更新账号密码，再关闭后重新开启「由云端执行」"
                | "结果待核实：云端写入后没有拿到明确的回读，请打开 Zepp Life 核对当天的步数"
        ) || m.contains("请到云端网页查看")
    })
}

/// 用服务端补发的原因回填历史上落成套话的云端记录。
///
/// `runs` 是 `/api/device/runs` 返回的原始条目（含 `detail`）。只改日志里已经存在、
/// id 为 `cloud-<run id>`、且内容属于旧套话的记录：用新记录的结果覆盖，保留原任务的
/// 名称与时间。返回改写的条数；一条都没改时不写盘。
pub fn backfill_details(
    data_dir: &Path,
    runs: &[serde_json::Value],
    cfg: &AppConfig,
) -> Result<usize> {
    let updates: Vec<RunRecord> = runs
        .iter()
        .filter_map(|run| build_cloud_record(cfg, run, false))
        .collect();
    if updates.is_empty() {
        return Ok(0);
    }
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut records = load(data_dir);
    let mut changed = 0;
    for old in records.iter_mut() {
        let Some(fresh) = updates.iter().find(|r| r.id == old.id) else {
            continue;
        };
        if !is_legacy_boilerplate(old) {
            continue;
        }
        if old.results == fresh.results && old.checkin == fresh.checkin {
            continue;
        }
        // 任务名与时间沿用旧记录（当时的快照），只换掉结果部分
        old.results = fresh.results.clone();
        old.checkin = fresh.checkin.clone();
        old.success = fresh.success;
        old.failed = fresh.failed;
        changed += 1;
    }
    if changed > 0 {
        let json = serde_json::to_vec_pretty(&records)?;
        crate::atomic::write(&data_file(data_dir), &json)?;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests;
