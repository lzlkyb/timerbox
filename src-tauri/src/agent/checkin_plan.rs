//! 模型路径的站点签到任务草稿。由 agent 注册表与运行时显式接入；本模块本身
//! 不登记工具，也不让模型接触站点会话或凭据。

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::types::{AgentChange, AgentPlan, FieldSource, Mode, Outcome, Risk};
use crate::agent::context::Snapshot;
use crate::agent::registry::{Confirm, ToolDef};
use crate::agent::types::AgentTurn;
use crate::app_state::AppState;
use crate::config::{self, AUTH_OK, Schedule, TaskConfig, TaskSpec};

pub const TASK_CREATE_CHECKIN: &str = "task.create_checkin";
pub const SITE_LIST_TEMPLATES: &str = "site.list_templates";
pub const SITE_LIST_CONNECTIONS: &str = "site.list_connections";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct CheckinCreateArgs {
    template_ref: String,
    connection_ref: String,
    #[serde(default)]
    name: String,
    times: Vec<String>,
    weekdays: Vec<u32>,
    #[serde(default)]
    jitter_mins: Option<u32>,
}

/// Confirmed plan payload. Values are captured from the current config, not supplied
/// by the model: template version, connection id and the complete schedule travel together.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct CheckinPlanArgs {
    template_id: String,
    template_version: u32,
    connection_id: String,
    name: String,
    schedule: StrictSchedule,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct StrictSchedule {
    times: Vec<String>,
    weekdays: Vec<u32>,
    jitter_mins: u32,
}

impl From<Schedule> for StrictSchedule {
    fn from(schedule: Schedule) -> Self {
        Self {
            times: schedule.times,
            weekdays: schedule.weekdays,
            jitter_mins: schedule.jitter_mins,
        }
    }
}

impl From<StrictSchedule> for Schedule {
    fn from(schedule: StrictSchedule) -> Self {
        Self {
            times: schedule.times,
            weekdays: schedule.weekdays,
            jitter_mins: schedule.jitter_mins,
        }
    }
}

fn no_args_schema() -> Value {
    json!({"type": "object", "properties": {}, "additionalProperties": false})
}

fn create_schema() -> Value {
    json!({
        "type": "object",
        "description": "为已有站点模板和已授权连接生成本机签到任务草稿；只生成计划，必须确认后才保存。",
        "properties": {
            "templateRef": {"type": "string", "minLength": 1, "description": "site.list_templates 返回的模板 ref"},
            "connectionRef": {"type": "string", "minLength": 1, "description": "site.list_connections 返回的稳定连接 ref"},
            "name": {"type": "string", "description": "任务名称，可留空使用站点默认名称"},
            "times": {"type": "array", "minItems": 1, "items": {"type": "string"}, "description": "本地时间，24 小时制 HH:MM"},
            "weekdays": {"type": "array", "minItems": 1, "items": {"type": "integer", "minimum": 0, "maximum": 6}, "description": "重复星期，0 是周日"},
            "jitterMins": {"type": "integer", "minimum": 0, "maximum": 120, "description": "随机延迟上限（分钟）"}
        },
        "required": ["templateRef", "connectionRef", "times", "weekdays"],
        "additionalProperties": false
    })
}

/// Definitions to append in the agent tool registry when this feature is wired.
pub fn definitions() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: SITE_LIST_TEMPLATES,
            version: 1,
            description: "列出可用签到模板的安全引用、名称和状态。",
            parameters: no_args_schema,
            risk: Risk::Readonly,
            confirmation: Confirm::Never,
            reads: &["site_templates"],
            writes: &[],
            external_side_effect: false,
        },
        ToolDef {
            name: SITE_LIST_CONNECTIONS,
            version: 1,
            description: "列出站点连接的安全引用、脱敏名称和授权状态；不返回凭据。",
            parameters: no_args_schema,
            risk: Risk::Readonly,
            confirmation: Confirm::Never,
            reads: &["site_connections"],
            writes: &[],
            external_side_effect: false,
        },
        ToolDef {
            name: TASK_CREATE_CHECKIN,
            version: 1,
            description: "为已有站点模板和已授权连接生成签到任务计划；确认后创建本机任务。",
            parameters: create_schema,
            risk: Risk::Write,
            confirmation: Confirm::Required,
            reads: &["site_templates", "site_connections"],
            writes: &["tasks"],
            external_side_effect: false,
        },
    ]
}

/// Safe site directory projection. The returned rows contain only ref, label and status.
pub fn list_templates(state: &AppState) -> Value {
    let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let templates: Vec<Value> = crate::checkin::registry::views(&cfg)
        .into_iter()
        .map(|view| {
            json!({
                "ref": safe_text(&view.template.id),
                "label": safe_text(&view.template.label),
                "status": view.status.label(),
            })
        })
        .collect();
    json!({"templates": templates})
}

/// Safe connection projection. Raw site identities, user agents, session data and tokens stay local.
pub fn list_connections(state: &AppState) -> Value {
    let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let connections: Vec<Value> = cfg
        .site_connections
        .iter()
        .map(|connection| {
            let template = crate::checkin::template::resolve(&cfg, &connection.template);
            let label = match template.as_ref() {
                Some(template) => format!(
                    "{} · {}",
                    safe_text(&template.label),
                    safe_text(&config::mask_user(&connection.account_label))
                ),
                None => safe_text(&config::mask_user(&connection.account_label)),
            };
            let status = if template.is_none() {
                "模板不可用"
            } else if connection.auth_state == AUTH_OK && !connection.account_id.is_empty() {
                "已授权"
            } else {
                "需重新授权"
            };
            json!({
                "ref": safe_text(&connection.id),
                "label": label,
                "status": status,
            })
        })
        .collect();
    json!({"connections": connections})
}

/// Build a plan from user/model refs and bind it to the current template version and schedule.
pub fn plan(state: &AppState, _snap: &Snapshot, args: &Value) -> Result<AgentPlan, String> {
    let args: CheckinCreateArgs =
        serde_json::from_value(args.clone()).map_err(|e| format!("签到任务参数不合法：{e}"))?;
    let schedule = Schedule {
        times: args.times,
        weekdays: args.weekdays,
        jitter_mins: args.jitter_mins.unwrap_or_default(),
    };
    crate::commands::validate_schedule(&schedule)?;
    crate::commands::validate_task_name(args.name.trim())?;

    let cfg = state
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let template = crate::checkin::template::resolve(&cfg, args.template_ref.trim())
        .ok_or_else(|| "没有这个签到模板，请先查看站点模板列表".to_string())?;
    let connection = cfg
        .site_connections
        .iter()
        .find(|connection| connection.id == args.connection_ref.trim());

    let mut missing = Vec::new();
    let connection_label = match connection {
        None => {
            missing.push("先在普通签到表单中连接该站点账号".to_string());
            "未选择授权连接".to_string()
        }
        Some(connection) if connection.template != template.id => {
            missing.push("请选择属于该模板的站点连接".to_string());
            "连接与模板不匹配".to_string()
        }
        Some(connection) => {
            let label = config::mask_user(&connection.account_label);
            if connection.auth_state != AUTH_OK || connection.account_id.is_empty() {
                missing.push("先重新连接站点账号".to_string());
            } else {
                let candidate = candidate_task(
                    &template.id,
                    &connection.id,
                    args.name.trim(),
                    schedule.clone(),
                );
                if !crate::checkin::acceptance::eligible(&cfg, &candidate, false) {
                    missing.push("该连接尚未通过自动签到验证".to_string());
                }
            }
            safe_text(&label)
        }
    };

    let shown_name = if args.name.trim().is_empty() {
        format!("{} 签到", template.label)
    } else {
        args.name.trim().to_string()
    };
    let bound = CheckinPlanArgs {
        template_id: template.id.clone(),
        template_version: template.version,
        connection_id: args.connection_ref.trim().to_string(),
        name: shown_name.clone(),
        schedule: schedule.clone().into(),
    };
    let target = format!("{} · {}", safe_text(&template.label), connection_label);
    let mut changes = vec![
        change(
            "site",
            "站点",
            safe_text(&template.label),
            FieldSource::User,
        ),
        change(
            "connection",
            "授权账号",
            connection_label,
            FieldSource::User,
        ),
        change(
            "templateVersion",
            "模板版本",
            template.version.to_string(),
            FieldSource::Existing,
        ),
        change("name", "任务名称", shown_name.clone(), FieldSource::User),
        change(
            "schedule",
            "执行时间",
            schedule_label(&schedule),
            FieldSource::User,
        ),
    ];
    changes.shrink_to_fit();

    Ok(AgentPlan {
        id: String::new(),
        tool: TASK_CREATE_CHECKIN.into(),
        risk: Risk::Write,
        goal: format!("创建「{}」签到任务", safe_text(&template.label)),
        target,
        location: "本机".into(),
        changes,
        missing,
        issues: Vec::new(),
        impact: "创建一项本机签到任务，按确认的时间表执行；站点连接与会话不会复制到模型。".into(),
        args: serde_json::to_value(bound).map_err(|e| e.to_string())?,
        confirmation_step: 0,
        editable: None,
        expires_at: None,
    })
}

/// Execute only a complete plan supplied by the post-confirmation runtime path.
pub fn execute(state: &AppState, plan: &AgentPlan) -> Result<AgentTurn, String> {
    if plan.tool != TASK_CREATE_CHECKIN || plan.risk != Risk::Write {
        return Err("这不是签到任务计划".into());
    }
    if !plan.missing.is_empty() || !plan.issues.is_empty() {
        return Err("签到计划仍缺少可执行条件".into());
    }
    let bound: CheckinPlanArgs = serde_json::from_value(plan.args.clone())
        .map_err(|e| format!("签到计划不完整，请重新整理：{e}"))?;
    let schedule: Schedule = bound.schedule.clone().into();
    crate::commands::validate_schedule(&schedule)?;
    crate::commands::validate_task_name(&bound.name)?;
    validate_dependencies(state, &bound)?;

    let id = crate::commands::add_checkin_task_agent_core(
        state,
        &bound.name,
        &bound.template_id,
        &bound.connection_id,
        schedule.clone(),
        Some(bound.template_version),
    )?;

    // Read back the persisted file, not only the in-memory config, before reporting success.
    let saved = config::load(&state.data_dir);
    let task = saved.tasks.iter().find(|task| task.id == id);
    let verified = task.is_some_and(|task| {
        task.enabled
            && !task.cloud
            && task.name == bound.name
            && task.schedule == schedule
            && task.spec.checkin_ref()
                == Some((bound.template_id.as_str(), bound.connection_id.as_str()))
    });
    let saved_template = crate::checkin::template::resolve(&saved, &bound.template_id);
    if !verified
        || !saved_template.is_some_and(|template| template.version == bound.template_version)
    {
        return Err("签到任务已保存，但回读核验未通过，请检查任务列表".into());
    }

    Ok(AgentTurn::text(
        Mode::Model,
        None,
        Outcome::Success,
        format!("已创建本机签到任务「{}」。", bound.name),
    ))
}

fn validate_dependencies(state: &AppState, bound: &CheckinPlanArgs) -> Result<(), String> {
    let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let template = crate::checkin::template::resolve(&cfg, &bound.template_id)
        .ok_or("签到模板已不存在，请重新整理计划")?;
    if template.version != bound.template_version {
        return Err("签到模板已更新，请重新整理计划".into());
    }
    let connection = cfg
        .site_connections
        .iter()
        .find(|connection| connection.id == bound.connection_id)
        .ok_or("站点授权已不存在，请重新连接后整理计划")?;
    if connection.template != bound.template_id
        || connection.auth_state != AUTH_OK
        || connection.account_id.is_empty()
    {
        return Err("站点授权已变更或失效，请重新连接后整理计划".into());
    }
    let candidate = candidate_task(
        &bound.template_id,
        &bound.connection_id,
        &bound.name,
        bound.schedule.clone().into(),
    );
    if !crate::checkin::acceptance::eligible(&cfg, &candidate, false) {
        return Err("站点授权尚未通过自动签到验证".into());
    }
    Ok(())
}

fn candidate_task(template: &str, connection: &str, name: &str, schedule: Schedule) -> TaskConfig {
    TaskConfig {
        id: String::new(),
        name: name.to_string(),
        enabled: true,
        cloud: false,
        schedule,
        spec: TaskSpec::SiteCheckin {
            template: template.to_string(),
            connection: connection.to_string(),
        },
    }
}

fn change(field: &str, label: &str, after: String, source: FieldSource) -> AgentChange {
    AgentChange {
        field: field.into(),
        label: label.into(),
        before: None,
        after,
        source,
    }
}

fn schedule_label(schedule: &Schedule) -> String {
    let days = schedule
        .weekdays
        .iter()
        .filter_map(|day| ["日", "一", "二", "三", "四", "五", "六"].get(*day as usize))
        .copied()
        .collect::<Vec<_>>()
        .join("、");
    format!(
        "{}，每周{}，随机延迟 {} 分钟",
        schedule.times.join("、"),
        days,
        schedule.jitter_mins
    )
}

fn safe_text(text: &str) -> String {
    text.chars()
        .filter(|ch| !ch.is_control())
        .take(100)
        .collect::<String>()
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Local;

    fn fixture(auth_state: &str) -> (AppState, String, String) {
        let template = crate::checkin::template::find("agentrouter.daily-login").unwrap();
        let connection_id = "site-connection-stable-1".to_string();
        let connection = config::SiteConnection {
            id: connection_id.clone(),
            template: template.id.clone(),
            origin: template.origin.clone(),
            login_method: template.methods[0].id.clone(),
            account_id: "private-account-id".into(),
            account_label: "ab***wxyz".into(),
            auth_state: auth_state.into(),
            user_agent: "private-user-agent".into(),
            ua_ch: None,
            bound_at: 1,
            paused_tasks: Vec::new(),
            verification: Default::default(),
        };
        let state = AppState::new(
            std::env::temp_dir().join(format!("timerbox_checkin_plan_{}", uuid::Uuid::new_v4())),
            config::AppConfig {
                site_connections: vec![connection],
                ..Default::default()
            },
        );
        (state, template.id.clone(), connection_id)
    }

    fn snapshot(state: &AppState) -> Snapshot {
        let cfg = state.config.lock().unwrap().clone();
        crate::agent::context::build(&cfg, &[], "plan", Local::now(), "签到")
    }

    fn create_args(template: &str, connection: &str) -> Value {
        json!({
            "templateRef": template,
            "connectionRef": connection,
            "name": "晚间签到",
            "times": ["20:15"],
            "weekdays": [1, 3, 5],
            "jitterMins": 4
        })
    }

    #[test]
    fn definitions_have_read_only_safe_lists_and_confirmed_write() {
        let definitions = definitions();
        assert_eq!(definitions.len(), 3);
        assert_eq!(definitions[0].risk, Risk::Readonly);
        assert_eq!(definitions[1].risk, Risk::Readonly);
        assert_eq!(definitions[2].risk, Risk::Write);
        assert_eq!(definitions[2].confirmation, Confirm::Required);
        assert_eq!((definitions[2].parameters)()["additionalProperties"], false);

        let (state, _, connection) = fixture(AUTH_OK);
        let output = list_connections(&state).to_string();
        assert!(output.contains(&connection));
        assert!(output.contains("ab"));
        assert!(!output.contains("private-account-id"));
        assert!(!output.contains("private-user-agent"));
        assert!(!output.contains("userAgent"));
    }

    #[test]
    fn plan_binds_version_connection_and_schedule_then_saves_and_reads_back() {
        let (state, template, connection) = fixture(AUTH_OK);
        let plan = plan(
            &state,
            &snapshot(&state),
            &create_args(&template, &connection),
        )
        .unwrap();
        assert_eq!(plan.tool, TASK_CREATE_CHECKIN);
        assert!(plan.missing.is_empty());
        assert_eq!(
            plan.args["templateVersion"],
            crate::checkin::template::find(&template).unwrap().version
        );
        assert_eq!(plan.args["connectionId"], connection);
        assert_eq!(plan.args["schedule"]["times"][0], "20:15");
        assert_eq!(plan.args["schedule"]["weekdays"], json!([1, 3, 5]));

        let turn = execute(&state, &plan).unwrap();
        assert_eq!(turn.outcome, Outcome::Success);
        let saved = config::load(&state.data_dir);
        let task = saved
            .tasks
            .iter()
            .find(|task| task.name == "晚间签到")
            .unwrap();
        assert_eq!(task.schedule.times, vec!["20:15".to_string()]);
        assert_eq!(task.schedule.weekdays, vec![1, 3, 5]);
        assert_eq!(task.schedule.jitter_mins, 4);
        assert_eq!(
            task.spec.checkin_ref(),
            Some((template.as_str(), connection.as_str()))
        );
        let _ = std::fs::remove_dir_all(&state.data_dir);
    }

    #[test]
    fn unauthorized_or_changed_connection_cannot_be_confirmed() {
        let (state, template, connection) = fixture(config::AUTH_NEEDS_REAUTH);
        let initial = plan(
            &state,
            &snapshot(&state),
            &create_args(&template, &connection),
        )
        .unwrap();
        let before = state.config.lock().unwrap().tasks.len();
        assert!(!initial.missing.is_empty());
        assert!(execute(&state, &initial).is_err());
        assert_eq!(state.config.lock().unwrap().tasks.len(), before);

        let (state, template, connection) = fixture(AUTH_OK);
        let confirmed = plan(
            &state,
            &snapshot(&state),
            &create_args(&template, &connection),
        )
        .unwrap();
        let before = state.config.lock().unwrap().tasks.len();
        state.config.lock().unwrap().site_connections.clear();
        assert!(execute(&state, &confirmed).is_err());
        assert_eq!(state.config.lock().unwrap().tasks.len(), before);
    }

    #[test]
    fn model_args_reject_unknown_fields_and_plan_rejects_wrong_tool() {
        let (state, template, connection) = fixture(AUTH_OK);
        let mut args = create_args(&template, &connection);
        args["token"] = json!("never accepted");
        assert!(plan(&state, &snapshot(&state), &args).is_err());

        let mut wrong = AgentPlan {
            id: String::new(),
            tool: "task.create".into(),
            risk: Risk::Write,
            goal: String::new(),
            target: String::new(),
            location: String::new(),
            changes: Vec::new(),
            missing: Vec::new(),
            issues: Vec::new(),
            impact: String::new(),
            args: json!({}),
            confirmation_step: 0,
            editable: None,
            expires_at: None,
        };
        assert!(execute(&state, &wrong).is_err());
        wrong.tool = TASK_CREATE_CHECKIN.into();
        assert!(execute(&state, &wrong).is_err());
    }
}
