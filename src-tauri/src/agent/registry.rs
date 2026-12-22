//! 工具目录：AI 能做的每一件事都在这里登记，模型只能按名称从中选择。
//!
//! 每个工具声明版本、参数 Schema、风险、确认策略和读写范围；运行时据此决定
//! 直接执行还是先出计划。参数校验不另引 JSON Schema 库——发给模型的 Schema 与
//! 这里的参数结构体一一对应，结构体带 `deny_unknown_fields`，多出来的键和拼错的
//! 字段在反序列化时就被拒掉。
//!
//! 工具名沿用方案的点分写法（`task.list`），对外稳定。OpenAI 接口的函数名只允许
//! 字母、数字、下划线和短横线，所以发往模型时换成 `task__list`，回来再还原。

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::types::Risk;

/// 确认策略。删除这类高风险动作必须连续确认两次。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Confirm {
    Never,
    Required,
    Double,
}

#[derive(Debug, Clone, Copy)]
pub struct ToolDef {
    pub name: &'static str,
    pub version: u32,
    pub description: &'static str,
    /// 发给模型的参数 Schema（JSON Schema）
    pub parameters: fn() -> Value,
    pub risk: Risk,
    pub confirmation: Confirm,
    pub reads: &'static [&'static str],
    pub writes: &'static [&'static str],
    pub external_side_effect: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TaskListArgs {
    /// 只看启用的任务
    #[serde(default)]
    pub enabled_only: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TaskGetArgs {
    /// 任务短引用（t1）、任务 id 或名称
    pub task_ref: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct RunListArgs {
    /// 最多看几条，1–20
    #[serde(default)]
    pub limit: Option<usize>,
}

/// 没有参数的工具。带上 `deny_unknown_fields`：模型凭空塞进来的条件不会被静默接受。
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoArgs {}

fn no_args_schema() -> Value {
    json!({ "type": "object", "properties": {}, "additionalProperties": false })
}

fn task_list_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "enabledOnly": { "type": "boolean", "description": "只返回启用的任务" } },
        "additionalProperties": false
    })
}

fn task_get_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "taskRef": { "type": "string", "minLength": 1, "description": "任务的短引用（如 t1）、任务 id 或名称" } },
        "required": ["taskRef"],
        "additionalProperties": false
    })
}

fn run_list_schema() -> Value {
    json!({
        "type": "object",
        "properties": { "limit": { "type": "integer", "minimum": 1, "maximum": 20, "description": "最多返回的记录数，默认 10" } },
        "additionalProperties": false
    })
}

fn task_create_schema() -> Value {
    json!({
        "type": "object",
        "description": "生成一份创建刷步任务的计划，等用户确认后才会真正创建。目前只支持 zepp-step。",
        "properties": {
            "name": { "type": "string", "description": "任务名称，可留空" },
            "accountRefs": { "type": "array", "items": { "type": "string" }, "description": "绑定的账号别名，如 [\"账号1\"]" },
            "times": { "type": "array", "items": { "type": "string" }, "description": "执行时点，24 小时制 HH:MM" },
            "weekdays": { "type": "array", "items": { "type": "integer", "minimum": 0, "maximum": 6 }, "description": "每周执行的星期，0 是周日" },
            "jitterMins": { "type": "integer", "minimum": 0, "maximum": 120, "description": "随机延后的最大分钟数；用户没说就不要传" },
            "inferred": { "type": "array", "items": { "type": "string" }, "description": "你推断出来、用户没有明说的字段名" }
        },
        "required": ["accountRefs", "times", "weekdays"],
        "additionalProperties": false
    })
}

fn task_run_schema() -> Value {
    json!({
        "type": "object",
        "description": "生成立即执行一项已启用本机任务的计划，等用户确认后才会真正运行。",
        "properties": {
            "taskRef": { "type": "string", "minLength": 1, "description": "任务的短引用（如 t1）、任务 id 或名称" }
        },
        "required": ["taskRef"],
        "additionalProperties": false
    })
}

fn task_duplicate_schema() -> Value {
    json!({
        "type": "object",
        "description": "生成一份复制本机刷步或站点签到任务的计划，等用户确认后才会新增。",
        "properties": {
            "taskRef": { "type": "string", "minLength": 1, "description": "任务短引用或名称" },
            "name": { "type": "string", "description": "副本名称；未提供时自动加“副本”" }
        },
        "required": ["taskRef"],
        "additionalProperties": false
    })
}

fn task_delete_schema() -> Value {
    json!({
        "type": "object",
        "description": "生成删除本机任务的高风险计划，必须由用户连续确认两次。",
        "properties": {
            "taskRef": { "type": "string", "minLength": 1, "description": "任务短引用或名称" }
        },
        "required": ["taskRef"],
        "additionalProperties": false
    })
}

fn task_update_schema() -> Value {
    json!({
        "type": "object",
        "description": "生成修改现有本机任务设置的预览计划，等用户确认后才会保存。只传需要改的字段；可暂停或恢复任务，但不能改执行位置和任务类型。",
        "properties": {
            "taskRef": { "type": "string", "minLength": 1, "description": "任务的短引用（如 t1）、任务 id 或名称" },
            "name": { "type": "string", "description": "新的任务名称" },
            "times": { "type": "array", "items": { "type": "string" }, "description": "新的执行时点，24 小时制 HH:MM，传了就整体替换" },
            "weekdays": { "type": "array", "items": { "type": "integer", "minimum": 0, "maximum": 6 }, "description": "新的每周执行星期，0 是周日，传了就整体替换" },
            "jitterMins": { "type": "integer", "minimum": 0, "maximum": 120, "description": "新的随机延后最大分钟数" },
            "accountRefs": { "type": "array", "items": { "type": "string" }, "description": "刷步任务要改绑的账号别名，如 [\"账号1\"]；只对刷步任务有效" },
            "enabled": { "type": "boolean", "description": "启用状态：false 暂停任务，true 恢复任务" },
            "inferred": { "type": "array", "items": { "type": "string" }, "description": "你推断出来、用户没有明说的字段名" }
        },
        "required": ["taskRef"],
        "additionalProperties": false
    })
}

fn account_enabled_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "accountRef": { "type": "string", "minLength": 1, "description": "账号别名，如账号1" },
            "enabled": { "type": "boolean", "description": "true 启用，false 停用" }
        },
        "required": ["accountRef", "enabled"],
        "additionalProperties": false
    })
}

fn settings_update_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "setting": { "type": "string", "enum": ["autostart", "sleepGapSecs"] },
            "enabled": { "type": "boolean", "description": "仅 autostart 使用" },
            "seconds": { "type": "integer", "minimum": 5, "maximum": 120, "description": "仅 sleepGapSecs 使用" }
        },
        "required": ["setting"],
        "additionalProperties": false
    })
}

/// 工具名。对外稳定，前端 `src/api/agent.ts` 里是同一份。
pub const TASK_LIST: &str = "task.list";
pub const TASK_GET: &str = "task.get";
pub const RUN_LIST: &str = "run.list";
pub const APP_STATUS: &str = "app.status";
pub const CLOUD_STATUS: &str = "cloud.status";
pub const ACCOUNT_LIST: &str = "account.list";
pub const TASK_CREATE: &str = "task.create";
pub const TASK_RUN: &str = "task.run";
pub const TASK_UPDATE: &str = "task.update";
pub const TASK_DUPLICATE: &str = "task.duplicate";
pub const TASK_DELETE: &str = "task.delete";
pub const ACCOUNT_SET_ENABLED: &str = "account.set_enabled";
pub const SETTINGS_UPDATE: &str = "settings.update";

static TOOLS: [ToolDef; 13] = [
    ToolDef {
        name: TASK_LIST,
        version: 1,
        description: "列出任务：名称、类型、是否启用、执行位置、时间表和下次执行时间。",
        parameters: task_list_schema,
        risk: Risk::Readonly,
        confirmation: Confirm::Never,
        reads: &["tasks"],
        writes: &[],
        external_side_effect: false,
    },
    ToolDef {
        name: TASK_GET,
        version: 1,
        description: "查看一项任务的详情和它最近几次的执行记录。",
        parameters: task_get_schema,
        risk: Risk::Readonly,
        confirmation: Confirm::Never,
        reads: &["task", "runs"],
        writes: &[],
        external_side_effect: false,
    },
    ToolDef {
        name: RUN_LIST,
        version: 1,
        description: "查看最近的执行记录：成功、失败、跳过和失败原因摘要。",
        parameters: run_list_schema,
        risk: Risk::Readonly,
        confirmation: Confirm::Never,
        reads: &["runs"],
        writes: &[],
        external_side_effect: false,
    },
    ToolDef {
        name: APP_STATUS,
        version: 1,
        description: "查看应用状态：下次执行、正在执行的任务、待核实的签到和配置提示。",
        parameters: no_args_schema,
        risk: Risk::Readonly,
        confirmation: Confirm::Never,
        reads: &["status"],
        writes: &[],
        external_side_effect: false,
    },
    ToolDef {
        name: CLOUD_STATUS,
        version: 1,
        description: "查看云端连接状态：是否配对、设备名、上次同步时间和最近的错误。",
        parameters: no_args_schema,
        risk: Risk::Readonly,
        confirmation: Confirm::Never,
        reads: &["cloud"],
        writes: &[],
        external_side_effect: false,
    },
    ToolDef {
        name: ACCOUNT_LIST,
        version: 1,
        description: "列出 Zepp Life 账号：脱敏后的名称、是否启用、有没有密码。",
        parameters: no_args_schema,
        risk: Risk::Readonly,
        confirmation: Confirm::Never,
        reads: &["accounts"],
        writes: &[],
        external_side_effect: false,
    },
    ToolDef {
        name: TASK_CREATE,
        version: 1,
        description: "生成创建刷步任务的计划。只生成计划，必须等用户确认后才会真正创建。",
        parameters: task_create_schema,
        risk: Risk::Write,
        confirmation: Confirm::Required,
        reads: &["accounts"],
        writes: &["tasks"],
        external_side_effect: false,
    },
    ToolDef {
        name: TASK_RUN,
        version: 1,
        description: "生成立即执行一项已启用本机任务的计划。只生成计划，必须等用户确认后才会真正运行；会新增一条执行记录。",
        parameters: task_run_schema,
        risk: Risk::External,
        confirmation: Confirm::Required,
        reads: &["task", "accounts"],
        writes: &["runs"],
        external_side_effect: true,
    },
    ToolDef {
        name: TASK_UPDATE,
        version: 1,
        description: "生成修改现有任务设置的预览计划（名称、执行时间、星期、随机延迟或刷步绑定账号）。只生成计划，等用户确认后才会保存。",
        parameters: task_update_schema,
        risk: Risk::Reversible,
        confirmation: Confirm::Required,
        reads: &["task", "accounts"],
        writes: &["tasks"],
        external_side_effect: false,
    },
    ToolDef {
        name: TASK_DUPLICATE,
        version: 1,
        description: "生成复制本机刷步或站点签到任务的计划；确认后创建一个启用状态的本机副本。",
        parameters: task_duplicate_schema,
        risk: Risk::Reversible,
        confirmation: Confirm::Required,
        reads: &["task", "accounts"],
        writes: &["tasks"],
        external_side_effect: false,
    },
    ToolDef {
        name: TASK_DELETE,
        version: 1,
        description: "生成删除一项本机任务的高风险计划；需要连续两次确认后才会删除。",
        parameters: task_delete_schema,
        risk: Risk::High,
        confirmation: Confirm::Double,
        reads: &["task"],
        writes: &["tasks"],
        external_side_effect: false,
    },
    ToolDef {
        name: ACCOUNT_SET_ENABLED,
        version: 1,
        description: "生成启用或停用一个 Zepp Life 账号的计划，并显示受影响的刷步任务；确认后才写入。",
        parameters: account_enabled_schema,
        risk: Risk::Reversible,
        confirmation: Confirm::Required,
        reads: &["accounts", "tasks"],
        writes: &["accounts"],
        external_side_effect: false,
    },
    ToolDef {
        name: SETTINGS_UPDATE,
        version: 1,
        description: "生成修改开机自启或账号间隔的计划；只允许 autostart 与 5 到 120 秒的 sleepGapSecs，确认后才生效。",
        parameters: settings_update_schema,
        risk: Risk::Reversible,
        confirmation: Confirm::Required,
        reads: &["settings"],
        writes: &["settings"],
        external_side_effect: false,
    },
];

pub fn all() -> Vec<ToolDef> {
    TOOLS
        .iter()
        .copied()
        .chain(super::checkin_plan::definitions())
        .chain(super::operations::definitions())
        .collect()
}

/// 按工具名查找。没登记的名字一律返回 `None`，调用方不得执行。
pub fn find(name: &str) -> Option<ToolDef> {
    all().into_iter().find(|tool| tool.name == name)
}

/// 发给模型的函数名：`task.list` → `task__list`。
pub fn wire_name(name: &str) -> String {
    name.replace('.', "__")
}

/// 把模型回传的函数名还原成工具名；没登记的返回 `None`。
pub fn tool_name(wire: &str) -> Option<&'static str> {
    find(&wire.replace("__", ".")).map(|tool| tool.name)
}

/// 按 Schema 校验参数。空参数当成 `{}`。
pub fn parse_args<T: DeserializeOwned>(def: &ToolDef, args: &Value) -> Result<T, String> {
    let args = if args.is_null() {
        json!({})
    } else {
        args.clone()
    };
    serde_json::from_value(args).map_err(|e| format!("工具 {} 的参数不合法：{e}", def.name))
}

/// OpenAI `tools` 格式的函数定义。
pub fn openai_tools() -> Vec<Value> {
    all()
        .into_iter()
        .map(|tool| {
            json!({
                "type": "function",
                "function": {
                    "name": wire_name(tool.name),
                    "description": tool.description,
                    "parameters": (tool.parameters)(),
                }
            })
        })
        .collect()
}

/// 写进系统提示的工具目录，给不支持原生工具调用的服务用。
pub fn catalog_text() -> String {
    let mut text = String::from("可用工具（只能从中选择，不能编造）：");
    for tool in all() {
        text.push_str(&format!(
            "\n- {}：{}参数 Schema：{}",
            tool.name,
            tool.description,
            (tool.parameters)()
        ));
    }
    text.push_str("\n需要查数据或创建任务时，只输出一行 JSON：{\"tool\":\"工具名\",\"args\":{...}}；其它情况直接用文字回答。");
    text.push_str("\n调用工具后，它的返回会出现在下一条用户消息里，标着「工具「某工具」的返回，不是用户说的话」：拿到返回后用文字回答，需要继续查再输出一行 JSON。");
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::types::TaskCreateArgs;

    #[test]
    fn every_tool_is_unique_versioned_and_safe_to_name() {
        let names: Vec<&str> = all().iter().map(|t| t.name).collect();
        let mut unique = names.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), names.len(), "工具名不能重复");
        for tool in all() {
            assert_eq!(tool.version, 1);
            assert!(!tool.name.is_empty());
            // 换成模型接口认的函数名后还得能还原
            assert_eq!(tool_name(&wire_name(tool.name)), Some(tool.name));
            // 没登记的动作一律找不到
            assert!(find(&format!("{}.run", tool.name)).is_none());
        }
    }

    #[test]
    fn write_tools_always_require_confirmation() {
        for tool in all() {
            match tool.risk {
                Risk::Readonly => assert_eq!(tool.confirmation, Confirm::Never),
                Risk::High => assert_eq!(tool.confirmation, Confirm::Double, "{}", tool.name),
                _ => assert_eq!(tool.confirmation, Confirm::Required, "{}", tool.name),
            }
            if tool.name == TASK_RUN {
                assert!(tool.external_side_effect);
            }
        }
    }

    #[test]
    fn unknown_fields_and_wrong_types_are_rejected() {
        let list = find("task.list").unwrap();
        assert!(parse_args::<TaskListArgs>(&list, &json!({ "enabledOnly": true })).is_ok());
        assert!(parse_args::<NoArgs>(&list, &Value::Null).is_ok());
        let err = parse_args::<TaskListArgs>(&list, &json!({ "enabledOnly": "yes" })).unwrap_err();
        assert!(err.contains("task.list"), "{err}");
        // 模型多塞一个筛选条件：不能静默接受
        assert!(parse_args::<TaskListArgs>(&list, &json!({ "filter": "today" })).is_err());

        let create = find("task.create").unwrap();
        let err = parse_args::<TaskCreateArgs>(&create, &json!({ "runNow": true })).unwrap_err();
        assert!(err.contains("task.create"), "{err}");
        // 立即执行走单独的 task.run，不在创建参数里混「顺便跑一次」
        assert_eq!(find(TASK_DELETE).unwrap().confirmation, Confirm::Double);
        let run = find("task.run").unwrap();
        let err = parse_args::<crate::agent::types::TaskRunArgs>(&run, &json!({})).unwrap_err();
        assert!(err.contains("task.run"), "{err}");
        assert_eq!(find("task.run").unwrap().risk, Risk::External);
        assert_eq!(find("task.update").unwrap().risk, Risk::Reversible);
    }

    #[test]
    fn wire_names_fit_the_function_name_pattern() {
        for tool in openai_tools() {
            let name = tool["function"]["name"].as_str().unwrap();
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
                "{name}"
            );
        }
    }

    #[test]
    fn catalog_lists_every_tool_for_json_mode() {
        let catalog = catalog_text();
        for tool in all() {
            assert!(catalog.contains(tool.name), "目录里缺少 {}", tool.name);
        }
    }
}
