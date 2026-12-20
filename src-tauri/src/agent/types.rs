//! AI 管家与前端交换的数据结构，与 `src/api/agent.ts` 一一对应，字段统一 camelCase。

use serde::{Deserialize, Serialize};

/// 风险等级，决定确认方式：只读直接执行，其余一律先出计划再确认。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Risk {
    Readonly,
    Reversible,
    Write,
    External,
    High,
}

/// 字段来源：用户明确说明、现有值、默认值、AI 推断、待确认。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldSource {
    User,
    Existing,
    Default,
    Inferred,
    Pending,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentChange {
    pub field: String,
    pub label: String,
    /// 修改现有对象时的原值；新建时为空
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    pub after: String,
    pub source: FieldSource,
}

/// `task.create` 的参数。账号用别名（账号1）引用，运行时再换成真实 id。
///
/// `deny_unknown_fields` 就是这里的 Schema 校验：模型或前端多塞的字段、拼错的键
/// 都在反序列化时被拒，不另引 JSON Schema 校验库。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct TaskCreateArgs {
    pub name: String,
    pub account_refs: Vec<String>,
    pub times: Vec<String>,
    pub weekdays: Vec<u32>,
    /// 用户没说随机延迟时为空，按默认值
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jitter_mins: Option<u32>,
    /// 模型自己推断、用户没有明说的字段名
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inferred: Vec<String>,
}

/// 一份等待确认的操作计划。确认前不产生任何副作用。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentPlan {
    pub id: String,
    pub tool: String,
    pub risk: Risk,
    /// 玥玥理解的目标
    pub goal: String,
    /// 操作对象；新建时为空
    pub target: String,
    /// 本机 / 云端
    pub location: String,
    pub changes: Vec<AgentChange>,
    /// 还缺的关键字段
    pub missing: Vec<String>,
    /// 后端校验发现的问题；非空时不能执行
    pub issues: Vec<String>,
    pub impact: String,
    pub args: TaskCreateArgs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepState {
    Done,
    Active,
    Pending,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentStep {
    pub key: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub state: StepState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    Ok,
    Warn,
    Danger,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentResultRow {
    /// 定位到原页面用的对象 id
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<Tone>,
}

/// 查询结果卡：紧凑列出真实数据，带读取时间。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentResultCard {
    pub tool: String,
    pub title: String,
    pub fetched_at: String,
    pub rows: Vec<AgentResultRow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Model,
    Local,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Answered,
    NeedInput,
    AwaitingConfirm,
    Executing,
    Success,
    Failed,
    Uncertain,
    Unavailable,
    /// 用户按了「停」，这一轮没有做完
    Cancelled,
}

/// 一轮对话进行到哪一步。只是过程，不是结果；界面用它更新玥玥的状态和提示条，
/// 真正的内容以最后返回的 [`AgentTurn`] 为准。
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", tag = "step")]
pub enum AgentProgress {
    /// 这句话已经交给模型，在等回应
    Thinking,
    /// 模型要看数据，正在读本机
    Reading { tool: String },
    /// 模型整理出了计划，等用户确认
    Planning,
    /// 这一轮不用模型：没有可用的模型，或者用户关掉了发送
    Local,
    /// 模型出了问题，这一轮改由本地规则处理
    Fallback { reason: String },
}

/// 一轮对话的返回：模式、结果、回复，以及要进时间线的卡片。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentTurn {
    pub mode: Mode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub outcome: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub results: Vec<AgentResultCard>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<AgentPlan>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub progress: Vec<AgentStep>,
    /// 面向用户的说明：为什么降级到本地规则、为什么不可用
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
}

impl AgentTurn {
    pub fn text(mode: Mode, model: Option<String>, outcome: Outcome, reply: String) -> Self {
        Self {
            mode,
            model,
            outcome,
            reply: Some(reply),
            results: Vec::new(),
            plan: None,
            progress: Vec::new(),
            notice: None,
        }
    }
}
