//! AI 管家与前端交换的数据结构，与 `src/api/agent.ts` 一一对应，字段统一 camelCase。

use serde::{Deserialize, Serialize};
use serde_json::Value;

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

/// `task.run` 的参数：立即执行一项已启用的本机任务。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TaskRunArgs {
    /// 任务短引用（t1）、任务 id 或名称
    pub task_ref: String,
    /// 生成计划时解析出的真实任务 id，供计划卡定位；模型传了也会被重算覆盖
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TaskDuplicateArgs {
    pub task_ref: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TaskDeleteArgs {
    pub task_ref: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct AccountEnabledArgs {
    pub account_ref: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SettingUpdateArgs {
    pub setting: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seconds: Option<u64>,
}

/// `task.update` 的参数：只改任务本身的设置，没传的字段保持原值。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct TaskUpdateArgs {
    /// 任务短引用（t1）、任务 id 或名称
    pub task_ref: String,
    /// 新的任务名称；不传不改
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// 新的执行时点；不传不改
    #[serde(skip_serializing_if = "Option::is_none")]
    pub times: Option<Vec<String>>,
    /// 新的重复星期（0 是周日）；不传不改
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weekdays: Option<Vec<u32>>,
    /// 新的随机延迟上限；不传不改
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jitter_mins: Option<u32>,
    /// 绑定账号别名；只对刷步任务有效
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_refs: Option<Vec<String>>,
    /// 启用状态；暂停和恢复任务时使用。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// 你推断出来、用户没有明说的字段名
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inferred: Vec<String>,
    /// 生成计划时解析出的真实任务 id，供计划卡定位；模型传了也会被重算覆盖
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

/// 计划卡编辑入参。旧的创建计划仍只发送 `TaskCreateArgs`，更新计划包含 `taskRef`。
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum TaskPlanArgs {
    Update(TaskUpdateArgs),
    Create(TaskCreateArgs),
}

/// 一份等待确认的操作计划。确认前不产生任何副作用。
///
/// `args` 按 `tool` 取对应形状：`task.create` 是 [`TaskCreateArgs`]、
/// `task.run` 是 [`TaskRunArgs`]、`task.update` 是 [`TaskUpdateArgs`]。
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
    pub args: Value,
    /// 高风险操作的确认进度：1 表示首次确认已完成，仍需再次确认。
    #[serde(default, skip_serializing_if = "u8_is_zero")]
    pub confirmation_step: u8,
    /// 更新计划可在确认前编辑的完整字段快照；创建/执行计划没有此项。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub editable: Option<TaskEditValues>,
    /// 计划的有效期（Unix 秒）。到点后不能再确认；旧版本或未登记的计划没有这个字段
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
}

fn u8_is_zero(value: &u8) -> bool {
    *value == 0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TaskEditValues {
    pub name: String,
    pub times: Vec<String>,
    pub weekdays: Vec<u32>,
    pub jitter_mins: u32,
    pub account_refs: Vec<String>,
    pub enabled: bool,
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
    /// 结果行可打开的原页面与稳定对象编号
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<AgentResultAction>,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<Tone>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentResultAction {
    pub page: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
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
    Executing {
        done: usize,
        total: usize,
        label: String,
    },
    /// 这一轮不用模型：没有可用的模型，或者用户关掉了发送
    Local,
    /// 模型出了问题，这一轮改由本地规则处理
    Fallback { reason: String },
    /// 模型正在逐段吐出回复文字，界面据此先显示，最终内容以整轮返回为准
    Delta { text: String },
}

/// 云端官方 AI 服务给这台设备的今日请求额度。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AgentQuota {
    /// 每个账号每天的请求上限；0 表示不限
    pub limit: u32,
    /// 今天还剩多少次；不限时为 `None`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining: Option<u32>,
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
    /// 走云端官方 AI 时带回的今日额度；其余情况为空
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota: Option<AgentQuota>,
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
            quota: None,
        }
    }
}

/// 给计划打上失效时间（Unix 秒）。计划一登记就定下来，重新校验不会续期。
/// `ttl` 是有效期，从 `created` 起算；已经过去的就从现在算剩余的。
pub fn stamp_expiry(plan: &mut AgentPlan, created: std::time::Instant, ttl: std::time::Duration) {
    let remaining = ttl.checked_sub(created.elapsed()).unwrap_or_default();
    plan.expires_at = Some(chrono::Utc::now().timestamp() + remaining.as_secs() as i64);
}
