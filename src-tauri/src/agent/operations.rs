//! Cloud, batch-run, and credential-entry operations. Runtime wiring is intentionally separate.

use serde::Deserialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use super::context::Snapshot;
use super::registry::{self, Confirm, ToolDef};
use super::runtime::AgentState;
use super::types::{
    AgentChange, AgentPlan, AgentProgress, AgentResultAction, AgentResultCard, AgentResultRow,
    AgentStep, AgentTurn, FieldSource, Mode, Outcome, Risk, StepState, Tone,
};
use crate::app_state::AppState;
use crate::commands::{batch_ids, trigger_task_outcome};

const TARGET: &str = "task.set_execution_target";
const CLOUD_SYNC: &str = "cloud.sync";
const CLOUD_RETRY: &str = "cloud.retry_credentials";
const CLOUD_TRIGGER: &str = "cloud.trigger";
const RUN_BATCH: &str = "task.run_batch";
pub const CREDENTIAL_CHECK: &str = "credential.check";
const CREDENTIAL_REAUTHORIZE: &str = "credential.reauthorize";

pub fn is_operation(name: &str) -> bool {
    matches!(
        name,
        TARGET
            | CLOUD_SYNC
            | CLOUD_RETRY
            | CLOUD_TRIGGER
            | RUN_BATCH
            | CREDENTIAL_CHECK
            | CREDENTIAL_REAUTHORIZE
    )
}

pub fn read_credentials(state: &AppState, args: &Value) -> Result<AgentTurn, String> {
    let def = definitions()
        .into_iter()
        .find(|def| def.name == CREDENTIAL_CHECK)
        .ok_or("授权状态工具不可用")?;
    let parsed: CredentialArgs = registry::parse_args(&def, args)?;
    let plan = make_plan(
        CREDENTIAL_CHECK,
        Risk::Readonly,
        "站点授权".into(),
        "本机".into(),
        json!({"connectionId":parsed.connection_id.unwrap_or_default()}),
        "查看授权状态".into(),
        String::new(),
    );
    credential_check(state, &plan)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct TargetArgs {
    task_ref: String,
    target: String,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct TaskRefArgs {
    task_ref: String,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct BatchArgs {
    task_refs: Vec<String>,
}
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct CredentialArgs {
    #[serde(default)]
    connection_id: Option<String>,
}

fn empty_schema() -> Value {
    json!({"type":"object","properties":{},"additionalProperties":false})
}
fn target_schema() -> Value {
    json!({"type":"object","properties":{"taskRef":{"type":"string","minLength":1},"target":{"type":"string","enum":["本机","云端"]}},"required":["taskRef","target"],"additionalProperties":false})
}
fn task_ref_schema() -> Value {
    json!({"type":"object","properties":{"taskRef":{"type":"string","minLength":1}},"required":["taskRef"],"additionalProperties":false})
}
fn batch_schema() -> Value {
    json!({"type":"object","properties":{"taskRefs":{"type":"array","minItems":1,"maxItems":10,"items":{"type":"string","minLength":1}}},"required":["taskRefs"],"additionalProperties":false})
}
fn credential_schema() -> Value {
    json!({"type":"object","properties":{"connectionId":{"type":"string","minLength":1}},"additionalProperties":false})
}

/// Definitions to append to the existing agent registry.
pub fn definitions() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: TARGET,
            version: 1,
            description: "生成任务执行位置切换计划；切到云端前检查连接及任务条件，确认后交由现有交接流程处理。",
            parameters: target_schema,
            risk: Risk::External,
            confirmation: Confirm::Required,
            reads: &["task", "cloud"],
            writes: &["tasks", "cloud"],
            external_side_effect: true,
        },
        ToolDef {
            name: CLOUD_SYNC,
            version: 1,
            description: "同步当前已连接设备的云端快照。",
            parameters: empty_schema,
            risk: Risk::External,
            confirmation: Confirm::Required,
            reads: &["cloud"],
            writes: &["cloud"],
            external_side_effect: true,
        },
        ToolDef {
            name: CLOUD_RETRY,
            version: 1,
            description: "重试上传本机任务所需的云端凭据；不返回凭据内容。",
            parameters: empty_schema,
            risk: Risk::External,
            confirmation: Confirm::Required,
            reads: &["cloud", "credentials"],
            writes: &["cloud"],
            external_side_effect: true,
        },
        ToolDef {
            name: CLOUD_TRIGGER,
            version: 1,
            description: "按本机任务列表中的稳定任务引用触发一项当前由云端执行的任务。",
            parameters: task_ref_schema,
            risk: Risk::External,
            confirmation: Confirm::Required,
            reads: &["task", "cloud"],
            writes: &["cloud_runs"],
            external_side_effect: true,
        },
        ToolDef {
            name: RUN_BATCH,
            version: 1,
            description: "生成最多 10 项本机任务的批量立即执行计划；逐项显示结果，停止只阻止后续派发。",
            parameters: batch_schema,
            risk: Risk::External,
            confirmation: Confirm::Required,
            reads: &["tasks", "runs"],
            writes: &["runs"],
            external_side_effect: true,
        },
        ToolDef {
            name: CREDENTIAL_CHECK,
            version: 1,
            description: "只读检查本机站点授权状态，不读取或返回令牌、密码。",
            parameters: credential_schema,
            risk: Risk::Readonly,
            confirmation: Confirm::Never,
            reads: &["credentials"],
            writes: &[],
            external_side_effect: false,
        },
        ToolDef {
            name: CREDENTIAL_REAUTHORIZE,
            version: 1,
            description: "生成重新授权入口计划；只打开安全导航，不自动登录或提交凭据。",
            parameters: credential_schema,
            risk: Risk::External,
            confirmation: Confirm::Required,
            reads: &["credentials"],
            writes: &[],
            external_side_effect: false,
        },
    ]
}

/// Create an operation plan. Every write plan stores stable IDs and a state fingerprint in args.
pub fn plan(
    state: &AppState,
    snap: &Snapshot,
    name: &str,
    args: &Value,
) -> Result<AgentPlan, String> {
    let def = definitions()
        .into_iter()
        .find(|d| d.name == name)
        .ok_or_else(|| format!("未支持的操作：{name}"))?;
    match name {
        TARGET => {
            let a: TargetArgs = registry::parse_args(&def, args)?;
            let task = find_task(snap, &a.task_ref)?;
            if a.target != "本机" && a.target != "云端" {
                return Err("执行位置只能是本机或云端".into());
            }
            if a.target == task.location {
                return Err("任务已经在目标位置执行".into());
            }
            if a.target == "云端" {
                if !crate::cloud::store::load(&state.data_dir).paired() {
                    return Err("尚未连接云端，不能切换执行位置".into());
                }
                if !matches!(task.kind.as_str(), "zepp-step" | "site-checkin") {
                    return Err("此任务类型暂不支持云端执行".into());
                }
            }
            Ok(make_plan(
                name,
                Risk::External,
                task.name.clone(),
                task.location.clone(),
                json!({"taskId":task.id,"target":a.target,"fingerprint":fingerprint(task)}),
                format!("将「{}」切换为{}执行", task.name, a.target),
                "确认后使用现有云端交接流程；上传或名额校验失败时保留原执行位置。".into(),
            ))
        }
        CLOUD_SYNC | CLOUD_RETRY => {
            let _: registry::NoArgs = registry::parse_args(&def, args)?;
            if !crate::cloud::store::load(&state.data_dir).paired() {
                return Err("尚未连接云端，不能执行此操作".into());
            }
            Ok(make_plan(
                name,
                Risk::External,
                "当前设备".into(),
                "云端".into(),
                json!({}),
                if name == CLOUD_SYNC {
                    "同步云端"
                } else {
                    "重试上传云端凭据"
                }
                .into(),
                "将访问当前已连接的云端；凭据内容不会进入对话结果。".into(),
            ))
        }
        CLOUD_TRIGGER => {
            let a: TaskRefArgs = registry::parse_args(&def, args)?;
            let task = find_task(snap, &a.task_ref)?;
            if task.location != "云端" {
                return Err("该任务当前不是云端任务".into());
            }
            if !crate::cloud::store::load(&state.data_dir).paired() {
                return Err("尚未连接云端，不能触发任务".into());
            }
            Ok(make_plan(
                name,
                Risk::External,
                task.name.clone(),
                "云端".into(),
                json!({"taskId":task.id,"fingerprint":fingerprint(task)}),
                format!("在云端触发「{}」", task.name),
                "仅触发本设备任务列表中的云端任务；按云端返回状态如实报告。".into(),
            ))
        }
        RUN_BATCH => {
            let a: BatchArgs = registry::parse_args(&def, args)?;
            if a.task_refs.is_empty() || a.task_refs.len() > 10 {
                return Err("批量执行需选择 1 到 10 项任务".into());
            }
            let mut ids = Vec::new();
            let mut labels = Vec::new();
            let mut fps = Vec::new();
            for reference in &a.task_refs {
                let task = find_task(snap, reference)?;
                if task.location != "本机" || !task.enabled {
                    return Err(format!("「{}」不是已启用的本机任务", task.name));
                }
                if ids.contains(&task.id) {
                    return Err("批量任务不能重复".into());
                }
                ids.push(task.id.clone());
                labels.push(task.name.clone());
                fps.push(fingerprint(task));
            }
            Ok(make_plan(
                name,
                Risk::External,
                labels.join("、"),
                "本机".into(),
                json!({"taskIds":ids,"fingerprint":fps}),
                format!("批量立即执行 {} 项任务", ids.len()),
                "任务按确认顺序逐项派发；停止只阻止尚未开始的项目。".into(),
            ))
        }
        CREDENTIAL_REAUTHORIZE => {
            let a: CredentialArgs = registry::parse_args(&def, args)?;
            let id = a.connection_id.unwrap_or_default();
            if !id.is_empty()
                && !state
                    .config
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .site_connections
                    .iter()
                    .any(|c| c.id == id)
            {
                return Err("该授权连接不存在，请先重新读取授权状态".into());
            }
            Ok(make_plan(
                name,
                Risk::External,
                if id.is_empty() {
                    "站点授权".into()
                } else {
                    id.clone()
                },
                "本机".into(),
                json!({"connectionId":id}),
                "打开站点重新授权入口".into(),
                "只打开专用授权页面；登录、扫码和凭据提交由你亲自完成。".into(),
            ))
        }
        CREDENTIAL_CHECK => Err("credential.check 是只读工具，应由运行时直接读取状态".into()),
        _ => Err(format!("未支持的操作：{name}")),
    }
}

fn fingerprint(task: &super::context::TaskView) -> Value {
    json!({"id":task.id,"name":task.name,"kind":task.kind,"enabled":task.enabled,"location":task.location})
}

/// Recheck stable target IDs and all state that affects the planned operation.
pub fn revalidate(state: &AppState, plan: &AgentPlan) -> Result<(), String> {
    match plan.tool.as_str() {
        TARGET | CLOUD_TRIGGER => {
            let id = plan.args["taskId"].as_str().ok_or("计划缺少稳定任务 ID")?;
            let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
            let task = cfg
                .tasks
                .iter()
                .find(|t| t.id == id)
                .ok_or("任务已删除，请重新生成计划")?;
            let fp = &plan.args["fingerprint"];
            if task.name != fp["name"].as_str().unwrap_or_default()
                || task.spec.kind_id() != fp["kind"].as_str().unwrap_or_default()
                || task.enabled != fp["enabled"].as_bool().unwrap_or(false)
                || (if task.cloud { "云端" } else { "本机" })
                    != fp["location"].as_str().unwrap_or_default()
            {
                return Err("任务状态已变化，请重新生成计划".into());
            }
            if plan.tool == TARGET
                && plan.args["target"] == "云端"
                && !crate::cloud::store::load(&state.data_dir).paired()
            {
                return Err("云端连接已不可用，请重新生成计划".into());
            }
            if plan.tool == CLOUD_TRIGGER && !crate::cloud::store::load(&state.data_dir).paired() {
                return Err("云端连接已不可用，请重新生成计划".into());
            }
        }
        RUN_BATCH => {
            let ids: Vec<String> = serde_json::from_value(plan.args["taskIds"].clone())
                .map_err(|_| "批量计划中的任务 ID 无效")?;
            let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
            let mut current = batch_ids(&cfg, Some(&ids));
            let mut planned = ids.clone();
            current.sort_unstable();
            planned.sort_unstable();
            if current != planned {
                return Err("批量任务集合或可执行状态已变化，请重新生成计划".into());
            }
        }
        CLOUD_SYNC | CLOUD_RETRY if !crate::cloud::store::load(&state.data_dir).paired() => {
            return Err("云端连接已不可用，请重新生成计划".into());
        }
        _ => {}
    }
    Ok(())
}

/// Execute a confirmed plan using the existing commands and run log.
pub fn execute(
    app: &AppHandle,
    mem: &AgentState,
    plan: &AgentPlan,
    session: &str,
    progress: &dyn Fn(AgentProgress),
) -> Result<AgentTurn, String> {
    let state = app.state::<AppState>();
    revalidate(&state, plan)?;
    let mut rows = Vec::new();
    let mut final_outcome = Outcome::Success;
    let reply: String;
    match plan.tool.as_str() {
        TARGET => {
            let enabled = plan.args["target"] == "云端";
            let id = plan.args["taskId"]
                .as_str()
                .ok_or("计划缺少任务 ID")?
                .to_owned();
            tauri::async_runtime::block_on(crate::commands::set_task_cloud(
                app.clone(),
                id,
                enabled,
                None,
            ))?;
            reply = if enabled {
                "任务已切换为云端执行。"
            } else {
                "任务已切回本机执行。"
            }
            .into();
        }
        CLOUD_SYNC => {
            tauri::async_runtime::block_on(crate::commands::sync_now(app.clone(), state))?;
            reply = "云端同步已完成。".into();
        }
        CLOUD_RETRY => {
            let view = tauri::async_runtime::block_on(crate::commands::retry_cloud_credentials(
                app.clone(),
            ))?;
            reply = if view.cred_error.is_empty() {
                "云端凭据重试完成。".into()
            } else {
                format!("云端凭据重试完成，仍有问题：{}", view.cred_error)
            };
        }
        CLOUD_TRIGGER => {
            let id = plan.args["taskId"]
                .as_str()
                .ok_or("计划缺少任务 ID")?
                .to_owned();
            let value = tauri::async_runtime::block_on(crate::commands::trigger_cloud_task(
                state,
                id.clone(),
            ))?;
            let (message, tone) = match value.status.as_str() {
                "queued" => ("已提交到云端队列。", Tone::Ok),
                "already_queued" => ("这项任务已经在云端队列中。", Tone::Ok),
                "already_done" => ("这项任务已经有完成结果。", Tone::Ok),
                "quota_full" => {
                    final_outcome = Outcome::Failed;
                    ("云端今日执行额度已满，暂未触发。", Tone::Warn)
                }
                "not_cloud" => {
                    final_outcome = Outcome::Failed;
                    ("这项任务当前不是云端任务，暂未触发。", Tone::Warn)
                }
                "paused" => {
                    final_outcome = Outcome::Failed;
                    ("这项任务已暂停，暂未触发。", Tone::Warn)
                }
                "failed" => {
                    final_outcome = Outcome::Failed;
                    ("云端拒绝了这次执行，暂未触发。", Tone::Warn)
                }
                _ => {
                    final_outcome = Outcome::Uncertain;
                    ("云端返回了无法识别的状态，结果待核对。", Tone::Warn)
                }
            };
            rows.push(AgentResultRow {
                id: Some(id.clone()),
                action: Some(AgentResultAction {
                    page: "plan".into(),
                    id: Some(id),
                }),
                title: "云端执行".into(),
                subtitle: Some(message.into()),
                value: Some(value.status),
                tone: Some(tone),
            });
            reply = message.into();
        }
        RUN_BATCH => {
            let ids: Vec<String> = serde_json::from_value(plan.args["taskIds"].clone())
                .map_err(|_| "批量计划中的任务 ID 无效")?;
            let initial = crate::run_log::load(&state.data_dir);
            let total = ids.len();
            let mut completed = 0;
            for (index, id) in ids.iter().enumerate() {
                if mem.stopped(session) {
                    break;
                }
                let name = state
                    .config
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .tasks
                    .iter()
                    .find(|t| t.id == *id)
                    .map(|t| t.name.clone())
                    .unwrap_or_else(|| id.clone());
                progress(AgentProgress::Executing {
                    done: index,
                    total,
                    label: name.clone(),
                });
                let outcome = trigger_task_outcome(app, id, "玥玥批量", None, false);
                let logs = crate::run_log::load(&state.data_dir);
                let record = logs
                    .iter()
                    .find(|r| !initial.iter().any(|old| old.id == r.id) && r.task_id == *id);
                let (subtitle, tone) = if let Some(log) = record {
                    (
                        format!("成功 {}，失败 {}", log.success, log.failed),
                        if log.failed == 0 {
                            Tone::Ok
                        } else {
                            Tone::Warn
                        },
                    )
                } else if let Some(reason) = outcome.skip_reason {
                    (format!("已跳过：{reason}"), Tone::Warn)
                } else {
                    ("没有读到本次执行日志，结果待核实".into(), Tone::Warn)
                };
                rows.push(AgentResultRow {
                    id: Some(id.clone()),
                    action: Some(AgentResultAction {
                        page: "plan".into(),
                        id: Some(id.clone()),
                    }),
                    title: name,
                    subtitle: Some(subtitle),
                    value: None,
                    tone: Some(tone),
                });
                completed += 1;
                progress(AgentProgress::Executing {
                    done: completed,
                    total,
                    label: rows.last().map(|r| r.title.clone()).unwrap_or_default(),
                });
            }
            reply = if completed < total {
                format!("已处理 {completed}/{total} 项，已停止派发剩余任务。")
            } else {
                format!("批量执行已处理 {completed} 项，逐项结果见下方。")
            };
        }
        CREDENTIAL_REAUTHORIZE => {
            let id = plan.args["connectionId"].as_str().unwrap_or_default();
            rows.push(AgentResultRow {
                id: (!id.is_empty()).then(|| id.to_string()),
                action: Some(AgentResultAction {
                    page: "accounts".into(),
                    id: (!id.is_empty()).then(|| id.to_string()),
                }),
                title: "去重新授权".into(),
                subtitle: Some("已定位到对应站点，登录或扫码由你亲自完成。".into()),
                value: None,
                tone: Some(Tone::Ok),
            });
            reply = "已打开账号页面并定位到对应站点，接下来请完成登录或扫码。".into();
        }
        CREDENTIAL_CHECK => return credential_check(&state, plan),
        _ => return Err(format!("未支持的计划：{}", plan.tool)),
    }
    let issue = rows.iter().any(|r| r.tone == Some(Tone::Warn));
    Ok(AgentTurn {
        mode: Mode::Local,
        model: None,
        outcome: if final_outcome == Outcome::Failed {
            Outcome::Failed
        } else if issue {
            Outcome::Uncertain
        } else {
            final_outcome
        },
        reply: Some(reply),
        results: if rows.is_empty() {
            Vec::new()
        } else {
            vec![AgentResultCard {
                tool: plan.tool.clone(),
                title: plan.goal.clone(),
                fetched_at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                rows,
                note: None,
            }]
        },
        plan: None,
        progress: vec![AgentStep {
            key: "operation".into(),
            title: plan.goal.clone(),
            detail: None,
            state: StepState::Done,
        }],
        notice: None,
        quota: None,
    })
}

fn credential_check(state: &AppState, plan: &AgentPlan) -> Result<AgentTurn, String> {
    let wanted = plan.args["connectionId"].as_str().unwrap_or_default();
    let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let rows = cfg
        .site_connections
        .iter()
        .filter(|c| wanted.is_empty() || c.id == wanted)
        .map(|c| AgentResultRow {
            id: Some(c.id.clone()),
            action: Some(AgentResultAction {
                page: "accounts".into(),
                id: Some(c.id.clone()),
            }),
            title: crate::checkin::template::resolve(&cfg, &c.template)
                .map(|t| t.label.clone())
                .unwrap_or_else(|| "未知站点".into()),
            subtitle: Some(
                if c.auth_state == crate::config::AUTH_OK && !c.account_id.is_empty() {
                    "授权已连接"
                } else {
                    "需要重新授权"
                }
                .into(),
            ),
            value: None,
            tone: Some(
                if c.auth_state == crate::config::AUTH_OK && !c.account_id.is_empty() {
                    Tone::Ok
                } else {
                    Tone::Warn
                },
            ),
        })
        .collect::<Vec<_>>();
    Ok(AgentTurn {
        mode: Mode::Local,
        model: None,
        outcome: Outcome::Success,
        reply: Some(format!(
            "读取到 {} 项授权状态；未读取或返回凭据内容。",
            rows.len()
        )),
        results: vec![AgentResultCard {
            tool: CREDENTIAL_CHECK.into(),
            title: "授权状态".into(),
            fetched_at: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            rows,
            note: None,
        }],
        plan: None,
        progress: Vec::new(),
        notice: None,
        quota: None,
    })
}

fn find_task<'a>(
    snap: &'a Snapshot,
    reference: &str,
) -> Result<&'a super::context::TaskView, String> {
    let key = reference.trim();
    let found = snap
        .tasks
        .iter()
        .filter(|t| t.reference == key || t.id == key || t.name == key)
        .collect::<Vec<_>>();
    match found.as_slice() {
        [task] => Ok(task),
        [] => Err(format!("任务「{key}」不存在")),
        _ => Err(format!("任务名「{key}」不唯一，请使用任务短引用")),
    }
}

fn make_plan(
    name: &str,
    risk: Risk,
    target: String,
    location: String,
    args: Value,
    goal: String,
    impact: String,
) -> AgentPlan {
    AgentPlan {
        id: String::new(),
        tool: name.into(),
        risk,
        goal,
        target: target.clone(),
        location,
        changes: vec![AgentChange {
            field: "operation".into(),
            label: "操作".into(),
            before: None,
            after: target,
            source: FieldSource::User,
        }],
        missing: Vec::new(),
        issues: Vec::new(),
        impact,
        args,
        confirmation_step: 0,
        editable: None,
        expires_at: None,
    }
}
