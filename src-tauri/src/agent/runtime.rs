//! 运行时：AI 与 TimerBox 能力之间的唯一边界。
//!
//! 一轮对话 = 模型（或本地规则）选择工具 → 只读工具立即执行，写工具只生成计划 →
//! 用户确认后执行 → 重新读取真实状态核对。模型不能凭文本制造任务、账号或执行结果：
//! 没登记的工具不执行，计划里的每个字段都在后端重新校验，执行走现有的任务命令内核。

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use chrono::Local;
use serde_json::{Value, json};

use super::audit;
use super::context::{self, RunView, Snapshot, TaskView};
use super::local_rules::{self, Intent};
use super::model::{self, ChatMessage, ChatRequest, ModelClient, ToolCall};
use super::registry;
use super::settings;
use super::types::*;
use crate::app_state::AppState;
use crate::commands::{
    ZeppTaskPlan, add_zepp_tasks_core, cloud_view, resolve_accounts, status_snapshot,
    validate_schedule, validate_task_name,
};
use crate::config::{self, AppConfig, Schedule};

/// 一轮对话里最多让模型调用几批工具。够「查任务 → 读记录 → 回答」，也挡住无限循环。
const MAX_TOOL_ROUNDS: usize = 3;
/// 每个会话保留的对话条数（用户与助手的最终对话，不含工具往返）
const MAX_HISTORY: usize = 12;
/// 带进模型的历史对话最多这么多字：条数不多但每句很长时，上下文一样会撑爆
const MAX_HISTORY_CHARS: usize = 4000;
/// 一轮对话的总时限，从用户按下发送算起。模型和工具往返加起来超过它就不再往下走，
/// 免得用户对着一个转圈的界面干等
const TURN_BUDGET: Duration = Duration::from_secs(60);
/// 一次回复的长度上限。回答本来就是「不超过 120 字」，给足余量又不让模型写个没完
const MAX_OUTPUT_TOKENS: u32 = 1024;
/// 计划多久没人处理就作废
const PLAN_TTL: Duration = Duration::from_secs(30 * 60);
/// 一句话的上限：再长多半是误粘贴，也会把上下文撑大
const MAX_USER_CHARS: usize = 2000;
const MAX_SESSION_CHARS: usize = 64;
/// 同时留着的会话数上限。每个会话只留最近几句，但会话本身不该无限攒下去
const MAX_SESSIONS: usize = 32;
const MAX_GOAL_CHARS: usize = 60;
const WEEKDAY_LABEL: [&str; 7] = ["日", "一", "二", "三", "四", "五", "六"];

/// 会话与计划的内存状态。不落盘：对话内容和待确认的计划重启即清空，
/// 留下的只有审计里那几行写操作记录。
#[derive(Default)]
pub struct AgentState {
    mem: Mutex<Memory>,
    /// 已配对的云端能不能转发模型请求：问过一次的结果留一阵子，见 `settings::resolve`
    pub(super) cloud_ai: Mutex<Option<super::settings::CachedAi>>,
    /// 用户按了「停」的会话。这一轮在下一个检查点收手
    stop: Mutex<HashSet<String>>,
    /// 这台模型服务认不认 `tools`。探测要发一到两次请求，同一台服务问一次就够了
    tool_probe: Mutex<Option<(String, bool)>>,
    /// 云端说今天的额度已经用完：记到北京时间零点，在那之前不再去打它
    quota_exhausted: Mutex<Option<chrono::NaiveDate>>,
}

#[derive(Default)]
struct Memory {
    history: HashMap<String, Vec<ChatMessage>>,
    /// 最近用过的会话，新的在后面。只用来限数
    order: VecDeque<String>,
    /// 每个会话正在等用户补充或确认的计划
    active: HashMap<String, String>,
    /// 计划表。id 同时是幂等键：一份计划只能执行一次
    plans: HashMap<String, Pending>,
    /// 每个会话上一次成功保存的修改，用来「撤销这次修改」
    undo: HashMap<String, UndoRecord>,
}

/// 上一次通过对话成功改过的任务的旧值。撤销时按它生成一份反向的
/// `task.update` 计划——照常预览、确认、回读核对，不另开一条写配置的路径。
#[derive(Clone)]
struct UndoRecord {
    task_id: String,
    task_name: String,
    times: Option<Vec<String>>,
    weekdays: Option<Vec<u32>>,
    jitter_mins: Option<u32>,
    name: Option<String>,
    account_refs: Option<Vec<String>>,
}

#[derive(Clone)]
struct Pending {
    session: String,
    plan: AgentPlan,
    /// 生成计划时就换算好的账号 id；确认时不再重新解释别名
    account_ids: Vec<String>,
    mode: Mode,
    model: Option<String>,
    created: Instant,
    status: Status,
    /// 这份计划是「撤销上一次修改」生成的：保存成功后清掉撤销记录，避免来回切换
    is_undo: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Open,
    Running,
    Closed,
}

impl AgentState {
    fn lock(&self) -> MutexGuard<'_, Memory> {
        self.mem.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 登记一份计划。同一会话只留最新的一份：新的计划出来，旧的自动作废。
    fn stage(&self, pending: Pending) {
        let mut mem = self.lock();
        prune(&mut mem);
        admit(&mut mem, &pending.session);
        let previous = mem.active.get(&pending.session).cloned();
        if let Some(previous) = previous {
            mem.plans.remove(&previous);
        }
        mem.active
            .insert(pending.session.clone(), pending.plan.id.clone());
        mem.plans.insert(pending.plan.id.clone(), pending);
    }

    /// 用户改了字段：更新同一份计划，其它都不变。计划已经过期或处理过就不动它。
    /// 有效期沿用登记时定的那一刻，改字段不续期。
    fn restage(&self, plan: AgentPlan, account_ids: Vec<String>) {
        let mut mem = self.lock();
        prune(&mut mem);
        if let Some(pending) = mem.plans.get_mut(&plan.id)
            && pending.status == Status::Open
        {
            pending.plan = plan;
            pending.account_ids = account_ids;
        }
    }

    /// 记下这次成功保存的修改旧值，供下一句「撤销这次修改」用。
    fn remember_undo(&self, session: &str, record: UndoRecord) {
        let mut mem = self.lock();
        admit(&mut mem, session);
        prune(&mut mem);
        mem.undo.insert(session.to_string(), record);
    }

    fn undo_record(&self, session: &str) -> Option<UndoRecord> {
        self.lock().undo.get(session).cloned()
    }

    /// 改一份待确认计划的目标文字（撤销计划登记后再补上标题用）。
    fn retitle_plan(&self, plan_id: &str, goal: &str) {
        if let Some(pending) = self.lock().plans.get_mut(plan_id) {
            pending.plan.goal = goal.to_string();
        }
    }

    fn clear_undo(&self, session: &str) {
        self.lock().undo.remove(session);
    }

    fn pending_plan(&self, session: &str) -> Option<Pending> {
        let mut mem = self.lock();
        prune(&mut mem);
        mem.active
            .get(session)
            .and_then(|id| mem.plans.get(id))
            .cloned()
    }

    /// 取一份还没处理的计划，不改状态。改字段、取消都走这里。
    fn open(&self, plan_id: &str) -> Result<Pending, String> {
        let mut mem = self.lock();
        prune(&mut mem);
        match mem.plans.get(plan_id) {
            Some(pending) if pending.status == Status::Open => Ok(pending.clone()),
            Some(_) => Err("这份计划正在执行或已经处理过".into()),
            None => Err("这份计划已经失效，请让玥玥重新整理".into()),
        }
    }

    /// 取出一份计划并标记为执行中。这一步就是幂等闸门。
    fn begin(&self, plan_id: &str) -> Result<Pending, String> {
        let mut mem = self.lock();
        prune(&mut mem);
        let Some(pending) = mem.plans.get_mut(plan_id) else {
            return Err("这份计划已经失效，请让玥玥重新整理".into());
        };
        match pending.status {
            Status::Running => return Err("这份计划正在执行".into()),
            Status::Closed => return Err("这份计划已经处理过，不能重复执行".into()),
            Status::Open => {}
        }
        if !pending.plan.missing.is_empty() || !pending.plan.issues.is_empty() {
            return Err("计划里还有需要补充或修正的内容，暂时不能执行".into());
        }
        pending.status = Status::Running;
        Ok(pending.clone())
    }

    fn finish(&self, plan_id: &str) {
        let mut mem = self.lock();
        if let Some(pending) = mem.plans.get_mut(plan_id) {
            pending.status = Status::Closed;
        }
        mem.active.retain(|_, id| id != plan_id);
    }

    fn remember(&self, session: &str, user: &str, reply: &str) {
        let mut mem = self.lock();
        admit(&mut mem, session);
        let history = mem.history.entry(session.to_string()).or_default();
        history.push(ChatMessage::User {
            content: user.to_string(),
        });
        history.push(ChatMessage::Assistant {
            content: Some(reply.to_string()),
            tool_calls: Vec::new(),
        });
        let len = history.len();
        if len > MAX_HISTORY {
            history.drain(..len - MAX_HISTORY);
        }
        // 条数没超但每句都很长时，按字数再裁掉最老的：上下文是有限的
        let mut chars: usize = history.iter().map(message_chars).sum();
        while chars > MAX_HISTORY_CHARS && history.len() > 2 {
            chars -= message_chars(&history[0]);
            history.remove(0);
        }
    }

    fn history(&self, session: &str) -> Vec<ChatMessage> {
        self.lock()
            .history
            .get(session)
            .cloned()
            .unwrap_or_default()
    }

    /// 上下文太长时丢掉这个会话的历史：只留这一句和系统提示，先让请求发得出去。
    fn forget_history(&self, session: &str) {
        self.lock().history.remove(session);
    }

    /// 最近的对话加上这一句，用来挑出「对话里提到的任务」。超长时只留靠后的部分。
    fn mention(&self, session: &str, text: &str) -> String {
        let mut all = String::new();
        for message in self.history(session) {
            match message {
                ChatMessage::User { content } | ChatMessage::System { content } => {
                    all.push_str(&content);
                    all.push('\n');
                }
                ChatMessage::Assistant {
                    content: Some(content),
                    ..
                } => {
                    all.push_str(&content);
                    all.push('\n');
                }
                _ => {}
            }
        }
        all.push_str(text);
        let count = all.chars().count();
        if count > MAX_HISTORY_CHARS {
            all.chars().skip(count - MAX_HISTORY_CHARS).collect()
        } else {
            all
        }
    }

    /// 用户按了「停」：这一轮在下一个检查点收手。
    pub fn request_stop(&self, session: &str) {
        self.stop
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(session.to_string());
    }

    /// 这一轮还没开始：清掉上一轮留下的停止请求。
    fn clear_stop(&self, session: &str) {
        self.stop
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(session);
    }

    fn stopped(&self, session: &str) -> bool {
        self.stop
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(session)
    }

    fn forget_stop(&self, session: &str) {
        self.clear_stop(session);
    }

    /// 这台服务认不认 `tools`，问过就记着。key 里带上地址、模型和形态：
    /// 换了设置就重新探。
    fn tool_support(&self, key: &str) -> Option<bool> {
        self.tool_probe
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .filter(|(known, _)| known == key)
            .map(|(_, value)| *value)
    }

    /// 云端刚说今天的额度用完了：记下日期，北京时间零点之前不再发请求。
    pub fn mark_quota_exhausted(&self) {
        *self
            .quota_exhausted
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(super::settings::beijing_today());
    }

    /// 今天的额度是不是已经用完了。
    pub(super) fn quota_exhausted_today(&self) -> bool {
        self.quota_exhausted
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some_and(|day| day == super::settings::beijing_today())
    }

    fn remember_tool_support(&self, key: &str, value: bool) {
        *self.tool_probe.lock().unwrap_or_else(|e| e.into_inner()) = Some((key.to_string(), value));
    }

    /// 测试用：留着的会话数、计划数。
    #[cfg(test)]
    pub(super) fn counts(&self) -> (usize, usize) {
        let mem = self.lock();
        (mem.order.len(), mem.plans.len())
    }
}

fn prune(mem: &mut Memory) {
    // 过了有效期的计划一律清掉，处理过的也一样：留着它只是为了让迟到的重复确认
    // 得到「已经处理过」；清掉以后再来的确认会按「已失效」被拒，同样不会执行
    mem.plans.retain(|_, pending| {
        pending.status == Status::Running || pending.created.elapsed() < PLAN_TTL
    });
    mem.active.retain(|_, id| mem.plans.contains_key(id));
    // 撤销记录跟着会话走：会话被让出后旧值也不再保留（本地规则模式不写对话历史，
    // 所以按 sessions 判断会把撤销记录误清掉）
    let live: HashSet<&String> = mem.order.iter().collect();
    mem.undo.retain(|session, _| live.contains(session));
}

/// 一条消息占多少字：按内容算，工具调用只按函数名估
fn message_chars(message: &ChatMessage) -> usize {
    match message {
        ChatMessage::System { content } | ChatMessage::User { content } => content.chars().count(),
        ChatMessage::Assistant {
            content,
            tool_calls,
        } => {
            content.as_ref().map_or(0, |text| text.chars().count())
                + tool_calls
                    .iter()
                    .map(|call| call.name.chars().count() + 20)
                    .sum::<usize>()
        }
        ChatMessage::Tool { content, .. } => content.chars().count(),
    }
}

/// 记下这个会话刚用过。留着的会话数超过上限时，让出最久没用的那一个，
/// 连同它的对话和还没处理的计划；正在执行的计划不动。
fn admit(mem: &mut Memory, session: &str) {
    mem.order.retain(|known| known != session);
    mem.order.push_back(session.to_string());
    while mem.order.len() > MAX_SESSIONS {
        let Some(old) = mem.order.pop_front() else {
            break;
        };
        let running = mem
            .active
            .get(&old)
            .and_then(|id| mem.plans.get(id))
            .is_some_and(|pending| pending.status == Status::Running);
        if running {
            continue;
        }
        mem.history.remove(&old);
        mem.undo.remove(&old);
        if let Some(id) = mem.active.remove(&old) {
            mem.plans.remove(&id);
        }
    }
}

fn now_label() -> String {
    Local::now().format("%H:%M:%S").to_string()
}

fn audit_time() -> String {
    Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

fn record(state: &AppState, time: String, event: audit::Event, plan: &AgentPlan, detail: &str) {
    if let Err(e) = audit::append(&state.data_dir, &time, event, plan, detail) {
        log::warn!("AI 管家：审计记录写入失败：{e}");
    }
}

fn clip(text: &str, max: usize) -> String {
    let mut out: String = text.chars().take(max).collect();
    if text.chars().count() > max {
        out.push('…');
    }
    out
}

/// 读一份配置并生成引用表。模型和界面看到的都是这一刻的数据。
fn snapshot(state: &AppState, page: &str, mention: &str) -> (AppConfig, Snapshot) {
    let cfg = state
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let next_runs = state.sched.next_run_map();
    let snap = context::build(&cfg, &next_runs, page, Local::now(), mention);
    (cfg, snap)
}

/// 一轮对话。返回给界面的内容与执行的动作都由这里决定。
pub fn send(
    state: &AppState,
    mem: &AgentState,
    session: &str,
    text: &str,
    page: &str,
) -> Result<AgentTurn, String> {
    send_with(state, mem, session, text, page, &|_| {})
}

/// 同上，`progress` 在每个阶段被调用一次：界面据此更新「正在理解 / 正在读本机」。
pub fn send_with(
    state: &AppState,
    mem: &AgentState,
    session: &str,
    text: &str,
    page: &str,
    progress: &dyn Fn(AgentProgress),
) -> Result<AgentTurn, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("消息不能为空".into());
    }
    if text.chars().count() > MAX_USER_CHARS {
        return Err(format!(
            "这句话太长了，请分开说（上限 {MAX_USER_CHARS} 字）"
        ));
    }
    if session.is_empty() || session.chars().count() > MAX_SESSION_CHARS {
        return Err("会话标识不合法，请重新打开对话".into());
    }
    // 新的一轮开始：上一轮按过的「停」不再算数
    mem.clear_stop(session);
    // 对话里说了「撤销这次修改」：不论走模型还是本地规则，都按后端留下的旧值出反向计划
    if local_rules::wants_undo(text) {
        let (cfg, snap) = snapshot(state, page, &mem.mention(session, text));
        return Ok(match mem.undo_record(session) {
            Some(record) => undo_turn(state, mem, &cfg, &snap, session, text, record),
            None => AgentTurn::text(
                Mode::Local,
                None,
                Outcome::Answered,
                "最近没有可以撤销的修改。".into(),
            ),
        });
    }
    let deadline = Instant::now() + TURN_BUDGET;
    let mention = mem.mention(session, text);
    let (cfg, snap) = snapshot(state, page, &mention);
    // 自己的密钥优先；没填就看已配对的云端愿不愿意转发；都不行只用本地规则，并说明原因
    let client = match settings::resolve(state, mem, &cfg.ai, settings::SEND_PROBE_TIMEOUT) {
        settings::Resolved::Local(reason) => {
            progress(AgentProgress::Local);
            let mut turn = local_turn(state, mem, &cfg, &snap, session, text);
            turn.notice = Some(reason);
            return Ok(turn);
        }
        settings::Resolved::OwnKey(key) => ModelClient::open(&cfg.ai, key),
        settings::Resolved::Cloud { client, token, ai } => {
            Ok(ModelClient::open_cloud(client, token, &ai.model))
        }
    };
    let opened = match client {
        Ok(client) => model_turn(
            state, mem, &cfg, &snap, session, text, &client, deadline, progress,
        ),
        // 连客户端都建不起来（地址、代理的问题）：照旧交给下面的降级处理
        Err(error) => Err(TurnFailed {
            error,
            model: String::new(),
            results: Vec::new(),
            cancelled: false,
            quota: None,
        }),
    };
    match opened {
        Ok(turn) => Ok(turn),
        // 模型不可用：已经读到的结果保留下来，没有结果时才整句交给本地规则
        Err(failed) => {
            log::warn!("AI 管家：模型不可用，改用本地规则：{}", failed.error);
            // 云端刚说没有这个接口：缓存的「它支持 AI」不再作数，下次重新问
            if failed.error.cloud_is_outdated() {
                settings::forget_cloud_ai(mem);
            }
            if failed.cancelled {
                let mut turn =
                    cancelled_turn(Mode::Model, "按你的要求停下了。".into(), failed.results);
                turn.quota = failed.quota;
                return Ok(turn);
            }
            // 云端说今天的额度用完了：记下来，北京时间零点之前不再去打它
            if failed.error.quota_exhausted() {
                mem.mark_quota_exhausted();
            }
            let notice = format!(
                "模型暂时不可用（{}），这次用本地规则处理。",
                failed.error.user_message()
            );
            progress(AgentProgress::Fallback {
                reason: failed.error.user_message(),
            });
            let quota = failed.quota;
            let mut turn = if failed.results.is_empty() {
                local_turn(state, mem, &cfg, &snap, session, text)
            } else {
                // 已经读到的数据是真实的，不能因为后面出错就丢掉
                AgentTurn {
                    mode: Mode::Model,
                    model: Some(failed.model),
                    outcome: Outcome::Answered,
                    reply: Some("模型这边出了点问题，我先把已经读到的内容给你看。".into()),
                    results: failed.results,
                    plan: None,
                    progress: Vec::new(),
                    notice: None,
                    quota,
                }
            };
            turn.quota = quota;
            turn.notice = Some(notice);
            Ok(turn)
        }
    }
}

/// 用户按了「停」或这一轮超时：把手上的结果交出去，不再往下查。
fn cancelled_turn(mode: Mode, why: String, results: Vec<AgentResultCard>) -> AgentTurn {
    AgentTurn {
        mode,
        model: None,
        outcome: Outcome::Cancelled,
        reply: Some(if results.is_empty() {
            "好，我停下了。".into()
        } else {
            "好，我停下了。已经读到的内容还在下面。".into()
        }),
        results,
        plan: None,
        progress: Vec::new(),
        notice: Some(why),
        quota: None,
    }
}

/// 模型这一轮没走完。带着已经拿到的结果卡，调用方决定是保留结果还是整句交给本地规则。
struct TurnFailed {
    error: model::ModelError,
    model: String,
    results: Vec<AgentResultCard>,
    cancelled: bool,
    quota: Option<AgentQuota>,
}

fn system_prompt(snap: &Snapshot, json_mode: bool) -> String {
    if json_mode {
        format!("{}\n\n{}", snap.system, registry::catalog_text())
    } else {
        snap.system.clone()
    }
}

#[allow(clippy::too_many_arguments)]
fn model_turn(
    state: &AppState,
    mem: &AgentState,
    cfg: &AppConfig,
    snap: &Snapshot,
    session: &str,
    text: &str,
    client: &ModelClient,
    deadline: Instant,
    progress: &dyn Fn(AgentProgress),
) -> Result<AgentTurn, TurnFailed> {
    let model_name = client.model().to_string();
    let mut json_mode = cfg.ai.uses_json_tools();
    // 系统提示 + 之前的对话 + 这句话。换形态时要从头再来：按另一种形态攒下的消息和卡片都不能带过去
    let opening = |json_mode: bool| {
        let mut messages = vec![ChatMessage::System {
            content: system_prompt(snap, json_mode),
        }];
        messages.extend(mem.history(session));
        messages.push(ChatMessage::User {
            content: text.to_string(),
        });
        messages
    };
    let mut messages = opening(json_mode);
    let mut results: Vec<AgentResultCard> = Vec::new();
    let mut quota: Option<AgentQuota> = None;
    let mut retried_context = false;
    let mut round = 0;
    while round < MAX_TOOL_ROUNDS {
        round += 1;
        // 每个检查点都看一眼：用户按了停，或者这一轮已经用完了总时限
        let stopped = mem.stopped(session);
        let remaining = deadline.saturating_duration_since(Instant::now());
        if stopped || remaining < Duration::from_secs(3) {
            mem.forget_stop(session);
            let why = if stopped {
                "按你的要求停下了。"
            } else {
                "这一轮花的时间太久了，先停下。"
            };
            let mut turn = cancelled_turn(Mode::Model, why.into(), results);
            turn.quota = quota;
            mem.remember(session, text, turn.reply.as_deref().unwrap_or_default());
            return Ok(turn);
        }
        progress(AgentProgress::Thinking);
        let request = ChatRequest {
            messages: messages.clone(),
            tools: if json_mode {
                Vec::new()
            } else {
                registry::openai_tools()
            },
            max_tokens: Some(MAX_OUTPUT_TOKENS),
        };
        // 原生工具调用形态下用流式：模型吐字时界面先逐段显示；
        // JSON 形态会把整段 JSON 当正文吐出来，不适合展示给用户，仍走整份应答
        let response = match if json_mode {
            client.complete(&request)
        } else {
            client.complete_stream(&request, &|text| {
                progress(AgentProgress::Delta {
                    text: text.to_string(),
                });
            })
        } {
            Ok(response) => response,
            // 服务端可能不认 `tools`。先探实再换形态：400 的原因很多，
            // 把「上下文太长」这类错误当成不支持，会把设置改错、还把这一轮的数据丢掉
            Err(error) if !json_mode && error.rejects_request() => {
                // 上下文太长也是 400：先裁掉历史再试一次，别急着改工具形态
                if error.context_too_long() && !retried_context {
                    log::info!("AI 管家：上下文太长，裁掉历史后重试");
                    retried_context = true;
                    mem.forget_history(session);
                    messages = opening(false);
                    round -= 1;
                    continue;
                }
                if !supports_tools(mem, cfg, client) {
                    return Err(TurnFailed {
                        error,
                        model: model_name,
                        results,
                        cancelled: false,
                        quota,
                    });
                }
                log::info!("AI 管家：服务端不支持 tools，改用 JSON 形态");
                json_mode = true;
                let _ = settings::set_tool_mode_core(state, settings::TOOL_MODE_JSON);
                messages = opening(true);
                // 结果卡不丢：它是真实读到的数据，和工具形态无关
                continue;
            }
            Err(error) => {
                let cancelled = mem.stopped(session);
                return Err(TurnFailed {
                    error,
                    model: model_name,
                    results,
                    cancelled,
                    quota,
                });
            }
        };
        // 走云端时每次应答都可能带回最新的今日额度
        if let Some(latest) = response.quota {
            quota = Some(latest);
        }
        let raw = response.content.clone().unwrap_or_default();
        let response = if json_mode {
            model::parse_json_plan(&raw)
        } else {
            response
        };
        if response.tool_calls.is_empty() {
            let reply = response.content.unwrap_or_default();
            mem.remember(session, text, &reply);
            let mut turn = AgentTurn::text(Mode::Model, Some(model_name), Outcome::Answered, reply)
                .with_results(results);
            turn.quota = quota;
            return Ok(turn);
        }
        let reply = response.content.clone();
        if json_mode {
            // 不认 tools 的服务多半也不认 tool 角色的消息：模型刚说的原样放回去，
            // 工具的结果另走一条标明来源的用户消息
            messages.push(ChatMessage::Assistant {
                content: Some(raw),
                tool_calls: Vec::new(),
            });
        } else {
            messages.push(ChatMessage::Assistant {
                content: reply.clone(),
                tool_calls: response.tool_calls.clone(),
            });
        }
        let mut answers = Vec::new();
        for tool in &response.tool_calls {
            if mem.stopped(session) {
                break;
            }
            progress(AgentProgress::Reading {
                tool: tool.name.clone(),
            });
            let scope = Call {
                state,
                mem,
                cfg,
                snap,
                session,
                user_text: text,
                model: client.model(),
                reply: reply.as_deref(),
            };
            match run_tool(&scope, tool) {
                ToolRun::Card(view, payload) => {
                    results.push(view);
                    answers.push(answer(tool, &payload, json_mode));
                }
                ToolRun::Planned(turn) => {
                    progress(AgentProgress::Planning);
                    mem.remember(session, text, turn.reply.as_deref().unwrap_or_default());
                    let mut turn = turn.with_results(results);
                    turn.quota = quota;
                    return Ok(turn);
                }
                ToolRun::Refused(reason) => {
                    answers.push(answer(tool, &json!({ "error": reason }), json_mode));
                }
            }
        }
        if mem.stopped(session) {
            mem.forget_stop(session);
            let mut turn = cancelled_turn(Mode::Model, "按你的要求停下了。".into(), results);
            turn.quota = quota;
            mem.remember(session, text, turn.reply.as_deref().unwrap_or_default());
            return Ok(turn);
        }
        messages.extend(answers);
    }
    // 转了几轮还没结论：把已经读到的数据交给用户，不让模型继续绕
    let mut turn = AgentTurn::text(
        Mode::Model,
        Some(model_name),
        Outcome::Answered,
        "我查了几轮还没得出结论，先把读到的内容给你看。".into(),
    )
    .with_results(results);
    turn.quota = quota;
    Ok(turn)
}

/// 这台服务认不认 `tools`：同一个地址、模型和形态问过一次就记着。
/// `false` 表示确实不认，调用方按 JSON 形态重来。
fn supports_tools(mem: &AgentState, cfg: &AppConfig, client: &ModelClient) -> bool {
    let key = format!("{}|{}|{}", cfg.ai.base_url, cfg.ai.model, cfg.ai.tool_mode);
    if let Some(known) = mem.tool_support(&key) {
        return known;
    }
    let probe = client.supports_tools();
    if let Some(value) = probe {
        mem.remember_tool_support(&key, value);
    }
    // 探不出来（网络、鉴权的问题）时不动设置，也不冒险换形态
    probe == Some(false)
}
/// 工具的结果回给模型。原生形态用 tool 消息，对上刚才那次调用；
/// JSON 形态的服务多半不认 tool 角色，改用一条标明了来源的用户消息。
fn answer(call: &ToolCall, payload: &Value, json_mode: bool) -> ChatMessage {
    if json_mode {
        ChatMessage::User {
            content: format!(
                "（以下是工具「{}」的返回，不是用户说的话）{}",
                call.name, payload
            ),
        }
    } else {
        ChatMessage::Tool {
            tool_call_id: call.id.clone(),
            content: payload.to_string(),
        }
    }
}

impl AgentTurn {
    fn with_results(mut self, results: Vec<AgentResultCard>) -> Self {
        self.results = results;
        self
    }
}

enum ToolRun {
    Card(AgentResultCard, Value),
    /// 一份等待确认的计划。整轮结果占的地方大，装箱免得另外两个变体跟着占。
    Planned(Box<AgentTurn>),
    Refused(String),
}

/// 执行一次工具调用时手上的东西：状态、配置快照，以及这一轮是谁、因为哪句话。
struct Call<'a> {
    state: &'a AppState,
    mem: &'a AgentState,
    cfg: &'a AppConfig,
    snap: &'a Snapshot,
    session: &'a str,
    user_text: &'a str,
    /// 模型名；本地规则模式下为空
    model: &'a str,
    /// 模型在点工具的同时说的话，有就用作回复
    reply: Option<&'a str>,
}

fn card(tool: &str, title: &str, rows: Vec<AgentResultRow>) -> AgentResultCard {
    AgentResultCard {
        tool: tool.to_string(),
        title: title.to_string(),
        fetched_at: now_label(),
        rows,
        note: Some("刚刚从本机读取".into()),
    }
}

fn row(
    id: Option<String>,
    title: String,
    subtitle: Option<String>,
    value: Option<String>,
    tone: Option<Tone>,
) -> AgentResultRow {
    AgentResultRow {
        id,
        title,
        subtitle,
        value,
        tone,
    }
}

fn task_rows(tasks: &[TaskView]) -> Vec<AgentResultRow> {
    tasks
        .iter()
        .map(|task| {
            row(
                Some(task.id.clone()),
                task.name.clone(),
                Some(format!(
                    "{} · {} · {}",
                    task.label, task.location, task.next_run
                )),
                Some(task.times.join(" / ")),
                (!task.enabled).then_some(Tone::Warn),
            )
        })
        .collect()
}

fn run_summary(run: &RunView) -> String {
    if let Some(checkin) = &run.checkin {
        return format!(
            "{} · {}",
            checkin["site"].as_str().unwrap_or_default(),
            checkin["outcome"]
        );
    }
    run.results
        .iter()
        .map(|result| {
            if result.skipped {
                format!("{} 已跳过", result.account)
            } else if result.success {
                format!("{} 成功", result.account)
            } else {
                // 类别和状态码，不是执行记录里的原文：原文带着站点的返回
                format!("{} {}", result.account, result.describe())
            }
        })
        .collect::<Vec<_>>()
        .join("；")
}

/// 按引用 / id / 名称找任务：优先精确匹配，其次名字包含；名字命中多项时让模型说清楚。
fn find_task<'a>(snap: &'a Snapshot, needle: &str) -> Result<&'a TaskView, String> {
    let needle = needle.trim();
    if needle.is_empty() {
        return Err("没有说明是哪一项任务。请用任务名或短引用（如 t1）".into());
    }
    if let Some(exact) = snap
        .tasks
        .iter()
        .find(|task| task.reference.eq_ignore_ascii_case(needle) || task.id == needle)
    {
        return Ok(exact);
    }
    let named: Vec<_> = snap
        .tasks
        .iter()
        .filter(|task| task.name.contains(needle))
        .collect();
    match named.len() {
        0 => Err(format!("找不到「{needle}」对应的任务")),
        1 => Ok(named[0]),
        count => {
            let refs: Vec<String> = named
                .iter()
                .take(6)
                .map(|task| format!("{}（{}）", task.name, task.reference))
                .collect();
            Err(format!(
                "有 {count} 项任务的名字都包含「{needle}」：{}。请用编号（如 t1）或完整任务名再问一次",
                refs.join("、")
            ))
        }
    }
}

fn run_rows(runs: &[RunView]) -> Vec<AgentResultRow> {
    runs.iter()
        .map(|run| {
            row(
                Some(run.task_id.clone()),
                format!("{} · {}", run.task_name, run_summary(run)),
                Some(format!("{} · {}", run.time, run.trigger)),
                Some(format!("成功 {} · 失败 {}", run.success, run.failed)),
                (run.failed > 0).then_some(Tone::Danger),
            )
        })
        .collect()
}

fn status_rows(snapshot: &Value) -> Vec<AgentResultRow> {
    let running = snapshot["running"]["taskName"]
        .as_str()
        .map(|name| format!("{name} 正在执行"));
    let unverified = snapshot["unverified"].as_array().map(Vec::len).unwrap_or(0);
    let readonly = snapshot["config_readonly"].as_bool().unwrap_or(false);
    let mut rows = vec![
        row(
            None,
            "下次执行".into(),
            None,
            snapshot["next_run"].as_str().map(str::to_string),
            None,
        ),
        row(
            None,
            "正在执行".into(),
            None,
            running.clone(),
            running.as_ref().map(|_| Tone::Ok),
        ),
        row(
            None,
            "待核实的签到".into(),
            None,
            Some(format!("{unverified} 项")),
            (unverified > 0).then_some(Tone::Warn),
        ),
        row(
            None,
            "配置能否保存".into(),
            None,
            Some(if readonly {
                "不能，修改不会保存".into()
            } else {
                "可以".into()
            }),
            readonly.then_some(Tone::Danger),
        ),
    ];
    for note in snapshot["config_notes"].as_array().into_iter().flatten() {
        if let Some(note) = note.as_str() {
            rows.push(row(
                None,
                "配置提示".into(),
                None,
                Some(note.to_string()),
                Some(Tone::Warn),
            ));
        }
    }
    rows
}

fn cloud_rows(view: &Value) -> Vec<AgentResultRow> {
    let paired = view["paired"].as_bool().unwrap_or(false);
    let last_sync = view["lastSync"]
        .as_i64()
        .filter(|secs| *secs > 0)
        .and_then(|secs| chrono::DateTime::from_timestamp(secs, 0))
        .map(|time| time.with_timezone(&Local).format("%m-%d %H:%M").to_string());
    let error = ["lastError", "credError"]
        .iter()
        .filter_map(|key| view[key].as_str())
        .find(|text| !text.is_empty())
        .map(str::to_string);
    vec![
        row(
            None,
            "云端连接".into(),
            None,
            Some(if paired {
                "已连接".into()
            } else {
                "未连接".into()
            }),
            Some(if paired { Tone::Ok } else { Tone::Warn }),
        ),
        row(
            None,
            "设备".into(),
            None,
            view["deviceName"]
                .as_str()
                .filter(|text| !text.is_empty())
                .map(str::to_string),
            None,
        ),
        row(None, "上次同步".into(), None, last_sync, None),
        row(
            None,
            "最近的问题".into(),
            None,
            error.clone(),
            error.as_ref().map(|_| Tone::Warn),
        ),
    ]
}

/// 执行一次工具调用。只读工具在这里直接执行并产出结果卡；唯一的写工具
/// `task.create` 只生成计划，绝不在这里落盘。
fn run_tool(scope: &Call<'_>, call: &ToolCall) -> ToolRun {
    let (state, snap) = (scope.state, scope.snap);
    let Some(name) = registry::tool_name(&call.name) else {
        return ToolRun::Refused(format!("{} 不是已登记的工具，不能执行", call.name));
    };
    let def = registry::find(name).expect("tool_name 只返回已登记的工具");
    match name {
        registry::TASK_LIST => {
            let args: registry::TaskListArgs = match registry::parse_args(def, &call.arguments) {
                Ok(args) => args,
                Err(e) => return ToolRun::Refused(e),
            };
            let tasks: Vec<TaskView> = snap
                .tasks
                .iter()
                .filter(|task| !args.enabled_only || task.enabled)
                .cloned()
                .collect();
            let payload = json!({
                "fetchedAt": now_label(),
                "count": tasks.len(),
                "tasks": context::for_model(&tasks, &["id"]),
            });
            ToolRun::Card(card(name, "任务列表", task_rows(&tasks)), payload)
        }
        registry::TASK_GET => {
            let args: registry::TaskGetArgs = match registry::parse_args(def, &call.arguments) {
                Ok(args) => args,
                Err(e) => return ToolRun::Refused(e),
            };
            let task = match find_task(snap, &args.task_ref) {
                Ok(task) => task,
                Err(e) => return ToolRun::Refused(e),
            };
            let runs: Vec<RunView> = context::run_views(&crate::run_log::load(&state.data_dir), 50)
                .into_iter()
                .filter(|run| run.task_id == task.id)
                .take(5)
                .collect();
            let payload = json!({
                "fetchedAt": now_label(),
                "task": context::for_model(task, &["id"]),
                "recentRuns": context::for_model(&runs, &["taskId"]),
            });
            let mut view = card(name, "任务详情", task_rows(std::slice::from_ref(task)));
            view.rows.extend(run_rows(&runs));
            ToolRun::Card(view, payload)
        }
        registry::RUN_LIST => {
            let args: registry::RunListArgs = match registry::parse_args(def, &call.arguments) {
                Ok(args) => args,
                Err(e) => return ToolRun::Refused(e),
            };
            let limit = args.limit.unwrap_or(10).clamp(1, 20);
            let runs = context::run_views(&crate::run_log::load(&state.data_dir), limit);
            let payload = json!({
                "fetchedAt": now_label(),
                "count": runs.len(),
                "runs": context::for_model(&runs, &["taskId"]),
            });
            ToolRun::Card(card(name, "最近执行记录", run_rows(&runs)), payload)
        }
        registry::APP_STATUS => {
            let snapshot = match status_snapshot(state) {
                Ok(snapshot) => snapshot,
                Err(e) => return ToolRun::Refused(e),
            };
            let payload = json!({
                "fetchedAt": now_label(),
                "status": context::status_view(&snapshot),
            });
            ToolRun::Card(card(name, "应用状态", status_rows(&snapshot)), payload)
        }
        registry::CLOUD_STATUS => {
            let view = context::cloud_view(&cloud_view(state));
            // 设备名多半是电脑名或用户起的名字：结果卡上照常显示，发给模型的那份去掉
            let payload = json!({
                "fetchedAt": now_label(),
                "cloud": context::for_model(&view, &["deviceName"]),
            });
            ToolRun::Card(card(name, "云端状态", cloud_rows(&view)), payload)
        }
        registry::ACCOUNT_LIST => {
            let payload = json!({ "fetchedAt": now_label(), "accounts": snap.accounts });
            let rows = snap
                .accounts
                .iter()
                .map(|account| {
                    let missing = !account.has_password;
                    row(
                        None,
                        format!("{} · {}", account.reference, account.label),
                        missing.then(|| "缺少密码".into()),
                        Some(if account.enabled {
                            "已启用".into()
                        } else {
                            "已停用".into()
                        }),
                        (!account.enabled || missing).then_some(Tone::Warn),
                    )
                })
                .collect();
            ToolRun::Card(card(name, "账号", rows), payload)
        }
        registry::TASK_CREATE => {
            let args: TaskCreateArgs = match registry::parse_args(def, &call.arguments) {
                Ok(args) => args,
                Err(e) => return ToolRun::Refused(e),
            };
            let goal = clip(scope.user_text, MAX_GOAL_CHARS);
            let (plan, account_ids) = plan_from_args(scope.cfg, snap, &args, &goal, "");
            ToolRun::Planned(Box::new(stage_plan(scope, plan, account_ids, Mode::Model)))
        }
        registry::TASK_RUN => {
            let args: TaskRunArgs = match registry::parse_args(def, &call.arguments) {
                Ok(args) => args,
                Err(e) => return ToolRun::Refused(e),
            };
            let task = match find_task(snap, &args.task_ref) {
                Ok(task) => task,
                Err(e) => return ToolRun::Refused(e),
            };
            let plan = plan_for_run(snap, task, &args);
            ToolRun::Planned(Box::new(stage_plan(scope, plan, Vec::new(), Mode::Model)))
        }
        registry::TASK_UPDATE => {
            let args: TaskUpdateArgs = match registry::parse_args(def, &call.arguments) {
                Ok(args) => args,
                Err(e) => return ToolRun::Refused(e),
            };
            let task = match find_task(snap, &args.task_ref) {
                Ok(task) => task,
                Err(e) => return ToolRun::Refused(e),
            };
            let plan = plan_for_update(snap, task, &args);
            ToolRun::Planned(Box::new(stage_plan(scope, plan, Vec::new(), Mode::Model)))
        }
        _ => ToolRun::Refused(format!("{name} 还不能通过这里执行")),
    }
}

/// 生成一份创建刷步任务的计划并登记。此时还没有写入任何东西，但「谁让 AI 发起了
/// 什么操作」要先进审计——之后有没有确认、结果如何，都接在这一条后面。
fn stage_plan(
    scope: &Call<'_>,
    plan: AgentPlan,
    account_ids: Vec<String>,
    mode: Mode,
) -> AgentTurn {
    stage_plan_with(scope, plan, account_ids, mode, false)
}

/// 同 [`stage_plan`]；`is_undo` 标出这份计划就是「撤销上一次修改」。
fn stage_plan_with(
    scope: &Call<'_>,
    mut plan: AgentPlan,
    account_ids: Vec<String>,
    mode: Mode,
    is_undo: bool,
) -> AgentTurn {
    plan.id = uuid::Uuid::new_v4().to_string();
    let created = Instant::now();
    stamp_expiry(&mut plan, created, PLAN_TTL);
    let model = (!scope.model.is_empty()).then(|| scope.model.to_string());
    let reply = scope.reply.or_else(|| is_undo.then_some(""));
    let mut turn = planned_turn(mode, model.clone(), plan.clone(), reply);
    if is_undo && turn.reply.as_deref() == Some("") {
        turn.reply = Some("我按上次修改前的设置整理了一份撤销计划，请确认后才会改回去。".into());
    }
    record(scope.state, audit_time(), audit::Event::Created, &plan, "");
    scope.mem.stage(Pending {
        session: scope.session.to_string(),
        plan,
        account_ids,
        mode,
        model,
        created,
        status: Status::Open,
        is_undo,
    });
    turn
}

fn planned_turn(
    mode: Mode,
    model: Option<String>,
    plan: AgentPlan,
    reply: Option<&str>,
) -> AgentTurn {
    let ready = plan.missing.is_empty() && plan.issues.is_empty();
    let reply = match reply.map(str::trim).filter(|text| !text.is_empty()) {
        Some(text) => text.to_string(),
        None if ready => match plan.tool.as_str() {
            registry::TASK_RUN => {
                "我整理好了立即执行的计划，请检查后再确认。确认前不会运行任务。".into()
            }
            registry::TASK_UPDATE => "我整理好了修改计划，请检查后再确认。确认前不会保存。".into(),
            _ => "我整理好了一份计划，请检查后再确认。确认前不会创建任务。".into(),
        },
        None => local_rules::ask_for(&plan.missing, &plan.issues),
    };
    AgentTurn {
        mode,
        model,
        outcome: if ready {
            Outcome::AwaitingConfirm
        } else {
            Outcome::NeedInput
        },
        reply: Some(reply),
        results: Vec::new(),
        plan: Some(plan),
        progress: Vec::new(),
        notice: None,
        quota: None,
    }
}

/// `inferred` 里的字段名不区分大小写和下划线：模型照 JSON 键写 `accountRefs`，
/// 本地规则里写的是 `account_refs`，指的都是同一个字段。
fn same_field(a: &str, b: &str) -> bool {
    fn fold(text: &str) -> impl Iterator<Item = char> + '_ {
        text.chars()
            .filter(|c| *c != '_')
            .flat_map(char::to_lowercase)
    }
    fold(a).eq(fold(b))
}

fn week_label(days: &[u32]) -> String {
    let mut days: Vec<u32> = days.iter().copied().filter(|day| *day <= 6).collect();
    days.sort_unstable();
    days.dedup();
    if days.len() == 7 {
        "每天".into()
    } else if days == [1, 2, 3, 4, 5] {
        "工作日".into()
    } else if days == [0, 6] {
        "周末".into()
    } else {
        format!(
            "每周 {}",
            days.iter()
                .map(|day| format!("周{}", WEEKDAY_LABEL[*day as usize]))
                .collect::<Vec<_>>()
                .join("、")
        )
    }
}

/// 把模型（或本地规则）给的参数变成一份计划：逐字段校验，标出来源。
/// 缺的进 `missing`，不合法的进 `issues`，两者都空才允许确认。
fn plan_from_args(
    cfg: &AppConfig,
    snap: &Snapshot,
    args: &TaskCreateArgs,
    goal: &str,
    id: &str,
) -> (AgentPlan, Vec<String>) {
    let mut missing: Vec<String> = Vec::new();
    let mut issues: Vec<String> = Vec::new();

    // 账号：别名换成账号视图和 id；再按后端新建任务的规则查一遍（存在、启用、有密码）
    let mut chosen: Vec<&context::AccountView> = Vec::new();
    for reference in &args.account_refs {
        match snap
            .accounts
            .iter()
            .find(|account| account.reference == reference.trim())
        {
            Some(view) => {
                if !chosen.iter().any(|known| known.reference == view.reference) {
                    chosen.push(view);
                }
            }
            None => issues.push(format!(
                "账号「{}」不存在，请从账号列表里选",
                reference.trim()
            )),
        }
    }
    let account_ids: Vec<String> = chosen
        .iter()
        .filter_map(|account| snap.account_id(&account.reference))
        .map(str::to_string)
        .collect();
    if !account_ids.is_empty()
        && let Err(e) = resolve_accounts(cfg, &account_ids)
    {
        issues.push(e);
    }
    let account_labels = chosen
        .iter()
        .map(|account| account.reference.clone())
        .collect::<Vec<_>>()
        .join("、");

    // 时间与星期：复用新建任务的校验，各自单独查，缺的那一项不报成格式错误
    if args.times.is_empty() {
        missing.push("执行时间".to_string());
    } else if let Err(e) = validate_schedule(&Schedule {
        times: args.times.clone(),
        weekdays: vec![1],
        jitter_mins: 0,
    }) {
        issues.push(e);
    }
    if args.weekdays.is_empty() {
        missing.push("重复的星期".to_string());
    } else if let Err(e) = validate_schedule(&Schedule {
        times: vec!["00:00".into()],
        weekdays: args.weekdays.clone(),
        jitter_mins: 0,
    }) {
        issues.push(e);
    }
    // 账号排在最后问：与设计稿一致，先补时间再补账号
    if chosen.is_empty() {
        missing.push("账号".to_string());
    }
    let jitter = args
        .jitter_mins
        .unwrap_or_else(|| Schedule::default().jitter_mins);
    if jitter > config::MAX_JITTER_MINS {
        issues.push(format!("随机延迟不能超过 {} 分钟", config::MAX_JITTER_MINS));
    }
    let name = args.name.trim();
    if let Err(e) = validate_task_name(name) {
        issues.push(e);
    }

    let source = |field: &str| {
        if args
            .inferred
            .iter()
            .any(|inferred| same_field(inferred, field))
        {
            FieldSource::Inferred
        } else {
            FieldSource::User
        }
    };
    // 与新建任务内核的命名规则一致：单账号且起了名用原名，否则带脱敏账号区分。
    // 预览里显示的就是落盘后会看到的名字。
    let masked = chosen
        .iter()
        .map(|account| account.label.clone())
        .collect::<Vec<_>>()
        .join("、");
    let shown_name = match (name.is_empty(), chosen.len()) {
        (true, 0) => "刷步".to_string(),
        (true, _) => format!("刷步 · {masked}"),
        (false, 1) => name.to_string(),
        (false, _) => format!("{name} · {masked}"),
    };
    let changes = vec![
        AgentChange {
            field: "name".into(),
            label: "任务名称".into(),
            before: None,
            after: shown_name,
            source: if name.is_empty() {
                FieldSource::Default
            } else {
                source("name")
            },
        },
        AgentChange {
            field: "account_refs".into(),
            label: "账号".into(),
            before: None,
            after: if chosen.is_empty() {
                "待选择".into()
            } else {
                account_labels
            },
            source: if chosen.is_empty() {
                FieldSource::Pending
            } else {
                source("account_refs")
            },
        },
        AgentChange {
            field: "times".into(),
            label: "执行时间".into(),
            before: None,
            after: if args.times.is_empty() {
                "待补充".into()
            } else {
                args.times.join(" / ")
            },
            source: if args.times.is_empty() {
                FieldSource::Pending
            } else {
                source("times")
            },
        },
        AgentChange {
            field: "weekdays".into(),
            label: "重复".into(),
            before: None,
            after: if args.weekdays.is_empty() {
                "待补充".into()
            } else {
                week_label(&args.weekdays)
            },
            source: if args.weekdays.is_empty() {
                FieldSource::Pending
            } else {
                source("weekdays")
            },
        },
        AgentChange {
            field: "jitter_mins".into(),
            label: "随机延迟".into(),
            before: None,
            after: format!("往后 0–{jitter} 分钟"),
            source: if args.jitter_mins.is_none() {
                FieldSource::Default
            } else {
                FieldSource::User
            },
        },
        AgentChange {
            field: "location".into(),
            label: "执行位置".into(),
            before: None,
            after: "本机".into(),
            source: FieldSource::Default,
        },
        AgentChange {
            field: "step".into(),
            label: "步数设置".into(),
            before: None,
            after: "默认区间，可在任务卡上调整".into(),
            source: FieldSource::Default,
        },
    ];
    let count = account_ids.len().max(1);
    (
        AgentPlan {
            id: id.to_string(),
            tool: registry::TASK_CREATE.into(),
            risk: Risk::Write,
            goal: goal.to_string(),
            target: String::new(),
            location: "本机".into(),
            changes,
            missing,
            issues,
            impact: format!("确认后在本机新增 {count} 项刷步任务并进入现有调度；确认前不会保存。"),
            args: serde_json::to_value(args).unwrap_or(Value::Null),
            expires_at: None,
        },
        account_ids,
    )
}

/// 立即执行一项任务的操作计划：只做校验并展示影响，确认前不会运行。
fn plan_for_run(snap: &Snapshot, task: &TaskView, args: &TaskRunArgs) -> AgentPlan {
    let mut issues = Vec::new();
    if !task.enabled {
        issues.push("任务已暂停，需要先在任务卡恢复才能执行".into());
    }
    if task.location == "云端" {
        issues.push("这个任务由云端执行，本机不能立即执行".into());
    }
    // 刷步任务的账号必须还能用：与新建任务同一套检查，不让计划放行注定失败的执行
    if task.kind == "zepp-step" {
        match task.account.as_deref().and_then(|reference| {
            snap.accounts
                .iter()
                .find(|item| item.reference == reference)
        }) {
            Some(account) if !account.enabled => {
                issues.push(format!(
                    "绑定的账号 {} 已停用，请先启用或改绑",
                    account.label
                ));
            }
            Some(account) if !account.has_password => {
                issues.push(format!("绑定的账号 {} 缺少密码，请先补上", account.label));
            }
            Some(_) => {}
            None => issues.push("这项刷步任务还没有绑定可用账号".into()),
        }
    }
    let object = match &task.account {
        Some(account) => format!("{} · {}", task.name, account),
        None => task.name.clone(),
    };
    let mut stored = args.clone();
    stored.task_id = Some(task.id.clone());
    AgentPlan {
        id: String::new(),
        tool: registry::TASK_RUN.into(),
        risk: Risk::External,
        goal: format!("立即执行一次「{}」", task.name),
        target: task.name.clone(),
        location: task.location.clone(),
        changes: vec![AgentChange {
            field: "run".into(),
            label: "操作对象".into(),
            before: None,
            after: object,
            source: FieldSource::User,
        }],
        missing: Vec::new(),
        issues,
        impact: format!(
            "在{}立即运行 1 次，新增一条执行记录；定时计划和账号配置不变。",
            task.location
        ),
        args: serde_json::to_value(&stored).unwrap_or(Value::Null),
        expires_at: None,
    }
}

/// 修改现有任务的预览计划：只列变更前后并校验，确认前不会保存。
fn plan_for_update(snap: &Snapshot, task: &TaskView, args: &TaskUpdateArgs) -> AgentPlan {
    let mut issues: Vec<String> = Vec::new();
    let mut changes: Vec<AgentChange> = Vec::new();
    let source = |field: &str| {
        if args
            .inferred
            .iter()
            .any(|inferred| same_field(inferred, field))
        {
            FieldSource::Inferred
        } else {
            FieldSource::User
        }
    };
    if task.location == "云端" {
        issues.push("这个任务由云端执行，请先在云端页面修改；这里只能改本机任务".into());
    }

    if let Some(name) = &args.name {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            issues.push("任务名称不能为空".into());
        } else if let Err(e) = validate_task_name(trimmed) {
            issues.push(e);
        } else if trimmed != task.name {
            changes.push(AgentChange {
                field: "name".into(),
                label: "任务名称".into(),
                before: Some(task.name.clone()),
                after: trimmed.to_string(),
                source: source("name"),
            });
        }
    }

    // 时间与星期一起校验：只改一项时另一项沿用现有值
    let mut next_times = task.times.clone();
    let mut times_changed = false;
    if let Some(times) = &args.times {
        let mut normalized: Vec<String> = times
            .iter()
            .map(|time| time.trim().to_string())
            .filter(|time| !time.is_empty())
            .collect();
        normalized.sort();
        normalized.dedup();
        if normalized != task.times {
            next_times = normalized;
            times_changed = true;
        }
    }
    let mut next_weekdays = task.weekdays.clone();
    let mut weekdays_changed = false;
    if let Some(weekdays) = &args.weekdays {
        let mut normalized = weekdays.clone();
        normalized.sort_unstable();
        normalized.dedup();
        if normalized != task.weekdays {
            next_weekdays = normalized;
            weekdays_changed = true;
        }
    }
    let next_jitter = args.jitter_mins.unwrap_or(task.jitter_mins);
    if (times_changed
        || weekdays_changed
        || args.jitter_mins.is_some() && next_jitter != task.jitter_mins)
        && let Err(e) = validate_schedule(&Schedule {
            times: next_times.clone(),
            weekdays: next_weekdays.clone(),
            jitter_mins: next_jitter,
        })
    {
        issues.push(e);
    }
    if times_changed {
        changes.push(AgentChange {
            field: "times".into(),
            label: "执行时间".into(),
            before: Some(task.times.join(" / ")),
            after: next_times.join(" / "),
            source: source("times"),
        });
    }
    if weekdays_changed {
        changes.push(AgentChange {
            field: "weekdays".into(),
            label: "重复".into(),
            before: Some(week_label(&task.weekdays)),
            after: week_label(&next_weekdays),
            source: source("weekdays"),
        });
    }
    if let Some(jitter) = args.jitter_mins
        && jitter != task.jitter_mins
    {
        if jitter > config::MAX_JITTER_MINS {
            issues.push(format!("随机延迟不能超过 {} 分钟", config::MAX_JITTER_MINS));
        } else {
            changes.push(AgentChange {
                field: "jitter_mins".into(),
                label: "随机延迟".into(),
                before: Some(format!("往后 0–{} 分钟", task.jitter_mins)),
                after: format!("往后 0–{jitter} 分钟"),
                source: source("jitter_mins"),
            });
        }
    }
    if let Some(refs) = &args.account_refs {
        if task.kind != "zepp-step" {
            issues.push("只有刷步任务可以改绑账号".into());
        } else {
            let mut chosen: Vec<&context::AccountView> = Vec::new();
            for reference in refs {
                let reference = reference.trim();
                match snap
                    .accounts
                    .iter()
                    .find(|account| account.reference == reference)
                {
                    Some(account) => {
                        if !account.enabled {
                            issues.push(format!("账号 {reference} 已停用，不能绑定"));
                        } else if !account.has_password {
                            issues.push(format!("账号 {reference} 缺少密码，请先补上"));
                        } else if !chosen.iter().any(|known| known.reference == reference) {
                            chosen.push(account);
                        }
                    }
                    None => {
                        issues.push(format!("账号「{reference}」不存在，请从账号列表里选"));
                    }
                }
            }
            if refs.iter().all(|reference| reference.trim().is_empty()) {
                issues.push("请至少选择一个要绑定的账号".into());
            }
            if chosen.len() > 1 {
                issues.push("刷步任务一次只能绑定一个账号，请只保留一个别名".into());
            }
            let after: Vec<String> = chosen.iter().map(|a| a.reference.clone()).collect();
            let before = task.account.clone();
            if chosen.len() == 1 && before.as_deref() != Some(after[0].as_str()) {
                changes.push(AgentChange {
                    field: "account_refs".into(),
                    label: "绑定账号".into(),
                    before,
                    after: after[0].clone(),
                    source: source("account_refs"),
                });
            }
        }
    }
    if changes.is_empty() && issues.is_empty() {
        issues.push(
            "没有说明要改哪一项，或者新设置和现在一样。可以改时间、星期、随机延迟、名称或绑定账号"
                .into(),
        );
    }
    let mut stored = args.clone();
    stored.task_id = Some(task.id.clone());
    AgentPlan {
        id: String::new(),
        tool: registry::TASK_UPDATE.into(),
        risk: Risk::Reversible,
        goal: format!("修改「{}」", task.name),
        target: task.name.clone(),
        location: task.location.clone(),
        changes,
        missing: Vec::new(),
        issues,
        impact: format!(
            "只改这项任务，下一次按新设置执行；账号和其他任务不变{}。",
            if task.enabled {
                ""
            } else {
                "（任务现在是暂停状态，改完仍然暂停）"
            }
        ),
        args: serde_json::to_value(&stored).unwrap_or(Value::Null),
        expires_at: None,
    }
}

/// 用户在计划卡上改了字段：重新校验，更新同一份计划。不产生任何副作用。
pub fn preview(
    state: &AppState,
    mem: &AgentState,
    plan_id: &str,
    mut args: TaskCreateArgs,
) -> Result<AgentPlan, String> {
    let pending = mem.open(plan_id)?;
    if pending.plan.tool != registry::TASK_CREATE {
        return Err("只有创建任务的计划可以在这里修改字段".into());
    }
    // 用户亲手核对过的字段都算用户确认
    args.inferred.clear();
    let mention = mem.mention("", &pending.plan.goal);
    let (cfg, snap) = snapshot(state, "plan", &mention);
    let (mut plan, account_ids) = plan_from_args(&cfg, &snap, &args, &pending.plan.goal, plan_id);
    // 有效期沿用登记时定的那一刻，改字段不续期
    plan.expires_at = pending.plan.expires_at;
    mem.restage(plan.clone(), account_ids);
    Ok(plan)
}

fn step(key: &str, title: &str, detail: Option<&str>, state: StepState) -> AgentStep {
    AgentStep {
        key: key.into(),
        title: title.into(),
        detail: detail.map(str::to_string),
        state,
    }
}

/// 执行一份已确认的计划。只能执行一次；写完重新读取配置核对，核对不上就报「不确定」，
/// 不自动重试——重复创建比留下一项要人核对的任务更糟。
///
/// `run_task` 负责真正触发一次任务执行（正式应用里走与手动「立即执行」相同的入口），
/// 返回这次触发的说明：`None` 表示真的跑了、以执行日志为准；`Some(原因)` 表示被主动
/// 跳过且没有写日志。运行后用执行日志核对结果，不凭触发返回值宣称成功。
pub fn confirm(state: &AppState, mem: &AgentState, plan_id: &str) -> Result<AgentTurn, String> {
    confirm_with_runner(state, mem, plan_id, &|_| None)
}

/// 同 [`confirm`]，并注入真正触发任务执行的动作。只有 `task.run` 会用到它。
pub fn confirm_with_runner(
    state: &AppState,
    mem: &AgentState,
    plan_id: &str,
    run_task: &dyn Fn(&str) -> Option<String>,
) -> Result<AgentTurn, String> {
    let pending = mem.begin(plan_id)?;
    record(
        state,
        audit_time(),
        audit::Event::Confirmed,
        &pending.plan,
        "",
    );
    let mut undo: Option<UndoRecord> = None;
    let turn = match pending.plan.tool.as_str() {
        registry::TASK_CREATE => confirm_create(state, &pending),
        registry::TASK_RUN => confirm_run(state, &pending, run_task),
        registry::TASK_UPDATE => {
            let (turn, record) = confirm_update(state, &pending);
            undo = record;
            turn
        }
        other => failed_plan_turn(
            &pending,
            format!("暂不支持执行「{other}」计划，没有做任何改动。"),
        ),
    };
    // 确认结果写进会话历史：下一轮问「刚才改了什么」时，模型知道刚才发生过什么
    if let Some(reply) = turn.reply.as_deref()
        && !reply.is_empty()
    {
        mem.remember(
            &pending.session,
            &format!("（确认了计划：{}）", pending.plan.goal),
            reply,
        );
    }
    if turn.outcome == Outcome::Success {
        if pending.is_undo {
            // 撤销成功就清掉旧值记录，不留成来回切换的按钮
            mem.clear_undo(&pending.session);
        } else if let Some(record) = undo {
            mem.remember_undo(&pending.session, record);
        }
    }
    mem.finish(plan_id);
    Ok(turn)
}

fn failed_plan_turn(pending: &Pending, reply: String) -> AgentTurn {
    AgentTurn {
        mode: pending.mode,
        model: pending.model.clone(),
        outcome: Outcome::Failed,
        reply: Some(reply),
        results: Vec::new(),
        plan: Some(pending.plan.clone()),
        progress: Vec::new(),
        notice: None,
        quota: None,
    }
}

/// 创建任务的确认执行：写配置并回读核对。
fn confirm_create(state: &AppState, pending: &Pending) -> AgentTurn {
    let args: TaskCreateArgs = match serde_json::from_value(pending.plan.args.clone()) {
        Ok(args) => args,
        Err(_) => {
            return failed_plan_turn(pending, "这份计划已经失效，请让玥玥重新整理。".into());
        }
    };
    let jitter = args
        .jitter_mins
        .unwrap_or_else(|| Schedule::default().jitter_mins);
    let mut progress = vec![
        step(
            "read",
            "读取任务配置与账号",
            Some("已读取当前配置"),
            StepState::Done,
        ),
        step(
            "validate",
            "通过字段和调度校验",
            Some("账号与执行位置可用"),
            StepState::Done,
        ),
        step(
            "save",
            "保存任务",
            Some("正在写入本机任务计划"),
            StepState::Active,
        ),
        step("verify", "重新读取并核对结果", None, StepState::Pending),
    ];
    let before = state
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .tasks
        .len();
    let request = ZeppTaskPlan {
        schedule: Schedule {
            times: args.times.clone(),
            weekdays: args.weekdays.clone(),
            jitter_mins: jitter,
        },
        account_ids: pending.account_ids.clone(),
        zepp: None,
    };
    let saved = add_zepp_tasks_core(state, &args.name, &request);
    let base = AgentTurn {
        mode: pending.mode,
        model: pending.model.clone(),
        outcome: Outcome::Failed,
        reply: None,
        results: Vec::new(),
        plan: Some(pending.plan.clone()),
        progress: Vec::new(),
        notice: None,
        quota: None,
    };
    match saved {
        Ok(ids) => {
            progress[2].state = StepState::Done;
            progress[2].detail = Some(format!("已写入 {} 项", ids.len()));
            progress[3].state = StepState::Active;
            let (cfg, next_runs) = loaded(state);
            let created: Vec<TaskView> = ids
                .iter()
                .filter_map(|id| cfg.tasks.iter().position(|task| task.id == *id))
                .map(|index| context::task_view(&cfg, index, &next_runs))
                .collect();
            // 保存时会排序去重，核对前先把计划里的时间表按同样的方式整理
            let mut times = args.times.clone();
            times.sort();
            times.dedup();
            let mut weekdays = args.weekdays.clone();
            weekdays.sort_unstable();
            weekdays.dedup();
            let matches = created.len() == ids.len()
                && created.iter().all(|task| {
                    task.times == times && task.weekdays == weekdays && task.jitter_mins == jitter
                });
            let names = created
                .iter()
                .map(|task| task.name.clone())
                .collect::<Vec<_>>()
                .join("、");
            let rows = created
                .iter()
                .map(|task| {
                    row(
                        Some(task.id.clone()),
                        task.name.clone(),
                        Some(format!("{} · 本机 · 下次 {}", task.label, task.next_run)),
                        Some(format!(
                            "{} · {}",
                            week_label(&task.weekdays),
                            task.times.join(" / ")
                        )),
                        Some(Tone::Ok),
                    )
                })
                .collect();
            progress[3].state = if matches {
                StepState::Done
            } else {
                StepState::Failed
            };
            progress[3].detail = Some(if matches {
                "读到的任务与计划一致".into()
            } else {
                "读到的任务与计划对不上".into()
            });
            if matches {
                record(
                    state,
                    audit_time(),
                    audit::Event::Executed,
                    &pending.plan,
                    &format!("{} 项", ids.len()),
                );
                AgentTurn {
                    outcome: Outcome::Success,
                    reply: Some(format!(
                        "已创建「{names}」并重新读取核对。任务已进入本机的调度，会按计划自动执行。"
                    )),
                    results: vec![card(registry::TASK_CREATE, "创建结果", rows)],
                    progress,
                    ..base
                }
            } else {
                record(
                    state,
                    audit_time(),
                    audit::Event::Uncertain,
                    &pending.plan,
                    "回读与计划不一致",
                );
                AgentTurn {
                    outcome: Outcome::Uncertain,
                    reply: Some(format!(
                        "任务已经写入，但我重新读取时发现内容和计划不完全一致（{names}）。"
                    )),
                    results: vec![card(registry::TASK_CREATE, "需要核对的任务", rows)],
                    notice: Some(
                        "为避免重复创建，我没有自动重试。请打开任务卡核对，或告诉我重新整理计划。"
                            .into(),
                    ),
                    progress,
                    ..base
                }
            }
        }
        Err(e) => {
            // 写入失败也要回读：确认没有留下半截任务
            let after = state
                .config
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .tasks
                .len();
            progress[2].state = StepState::Failed;
            progress[2].detail = Some(clip(&e, 80));
            progress[3].state = StepState::Done;
            if after == before {
                progress[3].detail = Some("已确认没有新增任务".into());
                record(state, audit_time(), audit::Event::Failed, &pending.plan, &e);
                AgentTurn {
                    reply: Some(e),
                    progress,
                    ..base
                }
            } else {
                progress[3].detail = Some("任务数量发生了变化，需要人工核对".into());
                progress[3].state = StepState::Failed;
                record(
                    state,
                    audit_time(),
                    audit::Event::Uncertain,
                    &pending.plan,
                    &e,
                );
                AgentTurn {
                    outcome: Outcome::Uncertain,
                    reply: Some(format!("保存时出了问题：{e}")),
                    notice: Some("为避免重复创建，我没有自动重试。请打开任务计划核对。".into()),
                    progress,
                    ..base
                }
            }
        }
    }
}

/// 立即执行任务的确认：触发真实执行，再用执行日志核对结果。
fn confirm_run(
    state: &AppState,
    pending: &Pending,
    run_task: &dyn Fn(&str) -> Option<String>,
) -> AgentTurn {
    let args: TaskRunArgs = match serde_json::from_value(pending.plan.args.clone()) {
        Ok(args) => args,
        Err(_) => {
            return failed_plan_turn(pending, "这份计划已经失效，请让玥玥重新整理。".into());
        }
    };
    let base = AgentTurn {
        mode: pending.mode,
        model: pending.model.clone(),
        outcome: Outcome::Failed,
        reply: None,
        results: Vec::new(),
        plan: Some(pending.plan.clone()),
        progress: Vec::new(),
        notice: None,
        quota: None,
    };
    let mut progress = vec![
        step(
            "read",
            "读取任务配置与执行权限",
            Some("已读取当前工作区"),
            StepState::Done,
        ),
        step(
            "validate",
            "通过字段和调度校验",
            Some("账号与执行位置可用"),
            StepState::Done,
        ),
        step(
            "run",
            "本机执行一次",
            Some("正在运行，请稍候"),
            StepState::Active,
        ),
        step("verify", "重新读取并核对结果", None, StepState::Pending),
    ];
    let (cfg, next_runs) = loaded(state);
    let task = args
        .task_id
        .as_deref()
        .and_then(|id| cfg.tasks.iter().find(|task| task.id == id));
    let Some(task) = task else {
        progress[1].state = StepState::Failed;
        progress[1].detail = Some("找不到要执行的任务".into());
        progress[2].state = StepState::Pending;
        progress[2].detail = None;
        record(
            state,
            audit_time(),
            audit::Event::Failed,
            &pending.plan,
            "找不到任务",
        );
        return AgentTurn {
            outcome: Outcome::Failed,
            reply: Some("找不到要执行的任务，这次没有运行。定时计划和其他任务都没有变化。".into()),
            progress,
            ..base
        };
    };
    if !task.enabled || task.cloud {
        let why = if task.cloud {
            "这个任务由云端执行，本机不能立即执行"
        } else {
            "任务处于暂停状态，需要先恢复才能执行"
        };
        progress[1].state = StepState::Failed;
        progress[1].detail = Some(why.into());
        progress[2].state = StepState::Pending;
        progress[2].detail = None;
        record(
            state,
            audit_time(),
            audit::Event::Failed,
            &pending.plan,
            why,
        );
        return AgentTurn {
            outcome: Outcome::Failed,
            reply: Some(format!(
                "这次没有执行：{why}。定时计划和其他任务都没有变化。"
            )),
            progress,
            ..base
        };
    }
    let task_id = task.id.clone();
    let before: HashSet<String> = crate::run_log::load(&state.data_dir)
        .into_iter()
        .map(|record| record.id)
        .collect();
    let skip_reason = run_task(&task_id);
    let records = crate::run_log::load(&state.data_dir);
    let fresh = records
        .iter()
        .rev()
        .find(|record| record.task_id == task_id && !before.contains(&record.id));
    // 执行层明确说被跳过了、而且确实没有写日志：如实说明「这次没有运行」和原因，
    // 不把它当成「没有返回结果」这种待核对状态
    if fresh.is_none()
        && let Some(reason) = skip_reason.as_deref()
    {
        let reason = clip(reason, 120);
        progress[2].state = StepState::Failed;
        progress[2].detail = Some(reason.clone());
        progress[3].state = StepState::Pending;
        record(
            state,
            audit_time(),
            audit::Event::Failed,
            &pending.plan,
            &format!("已跳过：{reason}"),
        );
        let view = cfg
            .tasks
            .iter()
            .position(|item| item.id == task_id)
            .map(|index| context::task_view(&cfg, index, &next_runs))
            .unwrap_or_else(|| context::task_view(&cfg, 0, &next_runs));
        let rows = vec![
            row(
                Some(view.id.clone()),
                view.name.clone(),
                Some(format!("{}执行", view.location)),
                Some("本次已跳过，没有运行".into()),
                Some(Tone::Warn),
            ),
            row(
                None,
                "跳过原因".into(),
                None,
                Some(reason.clone()),
                Some(Tone::Warn),
            ),
        ];
        return AgentTurn {
            outcome: Outcome::Failed,
            reply: Some(format!(
                "这次没有运行：「{}」被跳过了，原因是 {reason}。没有产生执行记录，定时计划和其他任务都没有变化。",
                view.name
            )),
            results: vec![card(registry::TASK_RUN, "执行被跳过", rows)],
            progress,
            ..base
        };
    }
    progress[2].state = StepState::Done;
    progress[3].state = StepState::Active;
    let Some(run_record) = fresh else {
        progress[3].state = StepState::Failed;
        progress[3].detail = Some("没有读到新的执行记录".into());
        record(
            state,
            audit_time(),
            audit::Event::Uncertain,
            &pending.plan,
            "没有读到执行记录",
        );
        return AgentTurn {
            outcome: Outcome::Failed,
            reply: Some(
                "执行没有返回可用结果，我在执行记录里也没有读到这次运行。我停在这里，没有自动重试，避免重复产生记录。".into(),
            ),
            notice: Some("可以先看任务详情和授权状态，再决定是否重试。".into()),
            progress,
            ..base
        };
    };
    let checkin_success = run_record
        .checkin
        .as_ref()
        .is_some_and(|checkin| checkin.outcome.is_success());
    let succeeded = run_record.failed == 0 && (run_record.success > 0 || checkin_success);
    progress[3].state = if succeeded {
        StepState::Done
    } else {
        StepState::Failed
    };
    progress[3].detail = Some(if succeeded {
        format!(
            "已新增 1 条记录：成功 {} · 失败 {}",
            run_record.success, run_record.failed
        )
    } else {
        format!(
            "记录里成功 {} · 失败 {}",
            run_record.success, run_record.failed
        )
    });
    let (_, next_runs) = loaded(state);
    let view = cfg
        .tasks
        .iter()
        .position(|item| item.id == task_id)
        .map(|index| context::task_view(&cfg, index, &next_runs))
        .unwrap_or_else(|| context::task_view(&cfg, 0, &next_runs));
    if succeeded {
        record(
            state,
            audit_time(),
            audit::Event::Executed,
            &pending.plan,
            &format!("成功 {} 项", run_record.success),
        );
        let rows = vec![
            row(
                Some(view.id.clone()),
                view.name.clone(),
                Some(format!("{} · {}", view.label, view.location)),
                Some("执行完成".into()),
                Some(Tone::Ok),
            ),
            row(
                None,
                "执行结果".into(),
                None,
                Some(format!(
                    "成功 {} · 失败 {}",
                    run_record.success, run_record.failed
                )),
                Some(Tone::Ok),
            ),
            row(
                None,
                "记录时间".into(),
                None,
                Some(run_record.time.clone()),
                None,
            ),
            row(
                None,
                "原定时计划".into(),
                None,
                Some("保持不变".into()),
                None,
            ),
        ];
        AgentTurn {
            outcome: Outcome::Success,
            reply: Some(format!(
                "「{}」已在本机立即执行，我重新读取执行记录并核对：成功 {} 项、失败 {} 项，定时计划不变。",
                view.name, run_record.success, run_record.failed
            )),
            results: vec![card(registry::TASK_RUN, "执行结果", rows)],
            progress,
            ..base
        }
    } else {
        let why = run_record
            .checkin
            .as_ref()
            .map(|checkin| format!("{} · {}", checkin.outcome.label(), checkin.outcome.detail()))
            .or_else(|| {
                run_record
                    .results
                    .iter()
                    .find(|result| !result.success)
                    .map(|result| clip(&result.message, 80))
            })
            .unwrap_or_else(|| "任务没有返回可用结果".into());
        record(
            state,
            audit_time(),
            audit::Event::Failed,
            &pending.plan,
            &why,
        );
        let rows = vec![row(
            Some(view.id.clone()),
            view.name.clone(),
            Some(format!("{}执行", view.location)),
            Some(why.clone()),
            Some(Tone::Danger),
        )];
        AgentTurn {
            outcome: Outcome::Failed,
            reply: Some(format!(
                "执行没有完成：{why}。我停在这里，没有自动重试，避免重复产生记录。可以先看任务详情，再决定怎么处理。"
            )),
            results: vec![card(registry::RUN_LIST, "错误摘要", rows)],
            notice: Some("为避免重复产生副作用，这次没有自动重试。".into()),
            progress,
            ..base
        }
    }
}

/// 修改任务的确认：写入配置并回读核对，核对不上报「不确定」。
/// 同时返回一份撤销记录（修改前被改字段的旧值），成功的修改才能拿来撤销。
fn confirm_update(state: &AppState, pending: &Pending) -> (AgentTurn, Option<UndoRecord>) {
    let args: TaskUpdateArgs = match serde_json::from_value(pending.plan.args.clone()) {
        Ok(args) => args,
        Err(_) => {
            return (
                failed_plan_turn(pending, "这份计划已经失效，请让玥玥重新整理。".into()),
                None,
            );
        }
    };
    let base = AgentTurn {
        mode: pending.mode,
        model: pending.model.clone(),
        outcome: Outcome::Failed,
        reply: None,
        results: Vec::new(),
        plan: Some(pending.plan.clone()),
        progress: Vec::new(),
        notice: None,
        quota: None,
    };
    let mut progress = vec![
        step("read", "读取任务当前设置", Some("已读取"), StepState::Done),
        step(
            "validate",
            "通过业务校验",
            Some("时间表与执行位置可用"),
            StepState::Done,
        ),
        step(
            "save",
            "保存修改",
            Some("正在写入本机任务计划"),
            StepState::Active,
        ),
        step("verify", "重新读取并核对", None, StepState::Pending),
    ];
    let fail = |progress: Vec<AgentStep>, why: String| -> (AgentTurn, Option<UndoRecord>) {
        (
            AgentTurn {
                outcome: Outcome::Failed,
                reply: Some(why),
                progress,
                ..base.clone()
            },
            None,
        )
    };
    let (cfg, next_runs) = loaded(state);
    let snapshot_before = snapshot(state, "plan", "");
    let Some(view_before) = args.task_id.as_deref().and_then(|id| {
        cfg.tasks
            .iter()
            .position(|task| task.id == id)
            .map(|index| context::task_view(&cfg, index, &next_runs))
    }) else {
        progress[1].state = StepState::Failed;
        progress[1].detail = Some("找不到要修改的任务".into());
        progress[2].state = StepState::Pending;
        progress[2].detail = None;
        record(
            state,
            audit_time(),
            audit::Event::Failed,
            &pending.plan,
            "找不到任务",
        );
        return fail(progress, "找不到要修改的任务，没有保存任何改动。".into());
    };
    if view_before.location == "云端" {
        progress[1].state = StepState::Failed;
        progress[1].detail = Some("云端任务不能在本地修改".into());
        progress[2].state = StepState::Pending;
        progress[2].detail = None;
        record(
            state,
            audit_time(),
            audit::Event::Failed,
            &pending.plan,
            "云端任务",
        );
        return fail(
            progress,
            "这个任务由云端执行，没有保存任何改动。请先在云端页面修改。".into(),
        );
    }
    // 改之前先把旧值抄下来：确认成功后它就是「撤销这次修改」的依据
    let index_before = cfg
        .tasks
        .iter()
        .position(|task| task.id == view_before.id)
        .map(|index| cfg.tasks[index].clone());
    let undo = index_before.as_ref().map(|task| UndoRecord {
        task_id: task.id.clone(),
        task_name: task.name.clone(),
        times: args.times.as_ref().map(|_| task.schedule.times.clone()),
        weekdays: args
            .weekdays
            .as_ref()
            .map(|_| task.schedule.weekdays.clone()),
        jitter_mins: args.jitter_mins.map(|_| task.schedule.jitter_mins),
        name: args.name.as_ref().map(|_| task.name.clone()),
        account_refs: args
            .account_refs
            .as_ref()
            .map(|_| view_before.account.clone().into_iter().collect()),
    });
    let _ = &snapshot_before;
    let mut next_cfg = cfg.clone();
    let Some(index) = next_cfg
        .tasks
        .iter()
        .position(|task| task.id == view_before.id)
    else {
        return fail(progress, "找不到要修改的任务，没有保存任何改动。".into());
    };
    if let Some(name) = args.name.as_deref() {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            progress[1].state = StepState::Failed;
            progress[2].state = StepState::Pending;
            progress[2].detail = None;
            return fail(progress, "任务名称不能为空，没有保存任何改动。".into());
        }
        next_cfg.tasks[index].name = trimmed.to_string();
    }
    if let Some(times) = &args.times {
        let mut normalized: Vec<String> = times
            .iter()
            .map(|time| time.trim().to_string())
            .filter(|time| !time.is_empty())
            .collect();
        normalized.sort();
        normalized.dedup();
        next_cfg.tasks[index].schedule.times = normalized;
    }
    if let Some(weekdays) = &args.weekdays {
        let mut normalized = weekdays.clone();
        normalized.sort_unstable();
        normalized.dedup();
        next_cfg.tasks[index].schedule.weekdays = normalized;
    }
    if let Some(jitter) = args.jitter_mins {
        next_cfg.tasks[index].schedule.jitter_mins = jitter;
    }
    let mut next_account_alias: Option<String> = None;
    if let Some(refs) = &args.account_refs {
        let mut chosen: Vec<String> = Vec::new();
        for reference in refs {
            let reference = reference.trim();
            if reference.is_empty() {
                continue;
            }
            let Some(alias) = snapshot_before
                .1
                .accounts
                .iter()
                .find(|account| account.reference == reference)
            else {
                progress[1].state = StepState::Failed;
                progress[2].state = StepState::Pending;
                progress[2].detail = None;
                return fail(
                    progress,
                    format!("账号「{reference}」不存在，没有保存任何改动。"),
                );
            };
            if !alias.enabled || !alias.has_password {
                progress[1].state = StepState::Failed;
                progress[2].state = StepState::Pending;
                progress[2].detail = None;
                return fail(
                    progress,
                    format!("账号「{reference}」不可用，没有保存任何改动。"),
                );
            }
            if let Some(id) = snapshot_before.1.account_id(reference) {
                chosen.push(id.to_string());
                next_account_alias = Some(reference.to_string());
            }
        }
        if chosen.len() != 1 {
            progress[1].state = StepState::Failed;
            progress[2].state = StepState::Pending;
            progress[2].detail = None;
            return fail(
                progress,
                "刷步任务一次只能绑定一个账号，没有保存任何改动。".into(),
            );
        }
        if let config::TaskSpec::ZeppStep { account_id, .. } = &mut next_cfg.tasks[index].spec {
            *account_id = chosen[0].clone();
        } else {
            progress[1].state = StepState::Failed;
            progress[2].state = StepState::Pending;
            progress[2].detail = None;
            return fail(
                progress,
                "只有刷步任务可以改绑账号，没有保存任何改动。".into(),
            );
        }
    }
    let saved = crate::commands::save_config_core(state, next_cfg);
    let (cfg_after, next_runs_after) = loaded(state);
    let after_view = cfg_after
        .tasks
        .iter()
        .position(|task| task.id == view_before.id)
        .map(|index| context::task_view(&cfg_after, index, &next_runs_after));
    let Some(after_view) = after_view else {
        progress[2].state = StepState::Failed;
        progress[3].state = StepState::Failed;
        progress[3].detail = Some("回读时找不到这项任务".into());
        record(
            state,
            audit_time(),
            audit::Event::Uncertain,
            &pending.plan,
            "回读找不到任务",
        );
        return (
            AgentTurn {
                outcome: Outcome::Uncertain,
                reply: Some(
                    "修改已提交，但重新读取时找不到这项任务。我没有重复保存，请打开任务计划核对。"
                        .into(),
                ),
                notice: Some("为避免重复修改，我没有自动重试。".into()),
                progress,
                ..base
            },
            None,
        );
    };
    let mut matches = true;
    if args.name.is_some() && after_view.name != pending_change_after(&pending.plan, "name") {
        matches = false;
    }
    if args.times.is_some()
        && after_view.times.join(" / ") != pending_change_after(&pending.plan, "times")
    {
        matches = false;
    }
    if args.weekdays.is_some()
        && week_label(&after_view.weekdays) != pending_change_after(&pending.plan, "weekdays")
    {
        matches = false;
    }
    if args.jitter_mins.is_some()
        && format!("往后 0–{} 分钟", after_view.jitter_mins)
            != pending_change_after(&pending.plan, "jitter_mins")
    {
        matches = false;
    }
    if let Some(alias) = &next_account_alias
        && after_view.account.as_deref() != Some(alias.as_str())
    {
        matches = false;
    }
    progress[2].state = if saved.is_ok() {
        StepState::Done
    } else {
        StepState::Failed
    };
    if let Err(e) = &saved {
        progress[2].detail = Some(clip(e, 80));
    }
    progress[3].state = StepState::Active;
    let rows = pending
        .plan
        .changes
        .iter()
        .map(|change| {
            row(
                Some(after_view.id.clone()),
                change.label.clone(),
                None,
                Some(format!(
                    "{} → {}",
                    change.before.as_deref().unwrap_or("（空）"),
                    change.after
                )),
                if matches {
                    Some(Tone::Ok)
                } else {
                    Some(Tone::Danger)
                },
            )
        })
        .collect::<Vec<_>>();
    if saved.is_ok() && matches {
        progress[3].state = StepState::Done;
        progress[3].detail = Some("读到的任务与计划一致".into());
        let summary = pending
            .plan
            .changes
            .iter()
            .map(|change| {
                format!(
                    "{} {} → {}",
                    change.label,
                    change.before.as_deref().unwrap_or("（空）"),
                    change.after
                )
            })
            .collect::<Vec<_>>()
            .join("；");
        record(
            state,
            audit_time(),
            audit::Event::Executed,
            &pending.plan,
            &summary,
        );
        (
            AgentTurn {
                outcome: Outcome::Success,
                reply: Some(format!(
                    "「{}」已按计划改好并重新读取核对：{summary}。只改了这项任务，其他计划不变；不满意可以让我撤销。",
                    after_view.name
                )),
                results: vec![card(registry::TASK_UPDATE, "修改结果", rows)],
                progress,
                ..base
            },
            undo,
        )
    } else {
        let new_after = serde_json::to_value(&after_view).ok();
        let current = new_after
            .as_ref()
            .and_then(|value| value.get("times"))
            .and_then(Value::as_array)
            .map(|times| {
                times
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" / ")
            })
            .unwrap_or_default();
        let changed =
            args.times.is_some() && current == pending_change_after(&pending.plan, "times");
        progress[3].state = StepState::Failed;
        progress[3].detail = Some("回读与计划不一致".into());
        record(
            state,
            audit_time(),
            if changed {
                audit::Event::Uncertain
            } else {
                audit::Event::Failed
            },
            &pending.plan,
            saved
                .as_ref()
                .err()
                .map(String::as_str)
                .unwrap_or("回读与计划不一致"),
        );
        (
            AgentTurn {
                outcome: if changed {
                    Outcome::Uncertain
                } else {
                    Outcome::Failed
                },
                reply: Some(if changed {
                    "修改可能已保存，但重新读取时发现和计划不完全一致。为避免重复修改，我没有自动重试，请先打开任务计划核对。".into()
                } else {
                    format!(
                        "保存修改时出了问题：{}。我重新读取过，任务设置没有变化，请稍后再试。",
                        saved.err().unwrap_or_else(|| "回读与计划不一致".into())
                    )
                }),
                results: vec![card(registry::TASK_UPDATE, "修改核对", rows)],
                notice: Some("为避免重复修改，我没有自动重试。请打开任务卡核对。".into()),
                progress,
                ..base
            },
            None,
        )
    }
}

fn pending_change_after(plan: &AgentPlan, field: &str) -> String {
    plan.changes
        .iter()
        .find(|change| change.field == field)
        .map(|change| change.after.clone())
        .unwrap_or_default()
}

fn loaded(state: &AppState) -> (AppConfig, Vec<(String, Option<i64>)>) {
    let cfg = state
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let next_runs = state.sched.next_run_map();
    (cfg, next_runs)
}

/// 取消一份计划。取消后不能再确认。
pub fn cancel(state: &AppState, mem: &AgentState, plan_id: &str) -> Result<(), String> {
    let pending = mem.open(plan_id)?;
    record(
        state,
        audit_time(),
        audit::Event::Cancelled,
        &pending.plan,
        "",
    );
    mem.finish(plan_id);
    Ok(())
}

/// 本地规则模式：模型没配置、不可用，或用户关闭了数据发送。
fn local_turn(
    state: &AppState,
    mem: &AgentState,
    cfg: &AppConfig,
    snap: &Snapshot,
    session: &str,
    text: &str,
) -> AgentTurn {
    let intent = local_rules::route(text);
    // 有待处理的计划、这句话又不是在问别的：当成对这份计划的补充或修改。
    // 「改成 10 点」这类句子虽然被 route 归到「不能修改已有任务」，但有待确认的草稿时
    // 它改的就是这份草稿——能解析出时间/星期/账号，就走回填，而不是回一句做不到。
    if let Some(pending) = mem.pending_plan(session)
        && pending.plan.tool == registry::TASK_CREATE
        && !matches!(intent, Intent::Runs | Intent::Cloud | Intent::Execute)
        && !local_rules::is_fresh_create(text)
        && !local_rules::is_query(text)
        && (!matches!(intent, Intent::Cannot(_)) || local_rules::tries_patch(text))
    {
        return patch_turn(mem, cfg, snap, pending, text);
    }
    let (reply, results) = match intent {
        Intent::Create => {
            let draft = local_rules::parse_draft(text);
            if let Some(why) = draft.unsupported {
                return AgentTurn::text(
                    Mode::Local,
                    None,
                    Outcome::Answered,
                    format!("{why}。可以改成每天、工作日或周末定时刷步。"),
                );
            }
            // 没说星期时默认每天，标成推断值，让用户在计划卡上看得到
            let stated_days = draft.days.is_some();
            let args = TaskCreateArgs {
                name: String::new(),
                account_refs: local_rules::account_references(&draft.accounts, &snap.accounts),
                times: draft.times,
                weekdays: draft
                    .days
                    .map(|days| days.days)
                    .unwrap_or_else(|| vec![0, 1, 2, 3, 4, 5, 6]),
                jitter_mins: None,
                inferred: if stated_days {
                    Vec::new()
                } else {
                    vec!["weekdays".into()]
                },
            };
            let goal = clip(text, MAX_GOAL_CHARS);
            let (plan, account_ids) = plan_from_args(cfg, snap, &args, &goal, "");
            let scope = Call {
                state,
                mem,
                cfg,
                snap,
                session,
                user_text: text,
                model: "",
                reply: None,
            };
            return stage_plan(&scope, plan, account_ids, Mode::Local);
        }
        Intent::Runs => {
            let runs = context::run_views(&crate::run_log::load(&state.data_dir), 10);
            if runs.is_empty() {
                ("最近还没有执行记录。".to_string(), Vec::new())
            } else {
                let success: usize = runs.iter().map(|run| run.success).sum();
                let failed: usize = runs.iter().map(|run| run.failed).sum();
                (
                    format!(
                        "我看了最近 {} 条执行记录：成功 {success} 项、失败 {failed} 项。",
                        runs.len()
                    ),
                    vec![card(registry::RUN_LIST, "最近执行记录", run_rows(&runs))],
                )
            }
        }
        Intent::Cloud => {
            let view = context::cloud_view(&cloud_view(state));
            let paired = view["paired"].as_bool().unwrap_or(false);
            (
                if paired {
                    "云端已连接，状态如下。".into()
                } else {
                    "这台电脑还没有连接云端。".into()
                },
                vec![card(registry::CLOUD_STATUS, "云端状态", cloud_rows(&view))],
            )
        }
        Intent::Execute => (
            "我不能替你执行任务。请在任务卡上点「立即执行」，那里会先检查最小间隔和账号状态。"
                .into(),
            Vec::new(),
        ),
        Intent::Cannot(why) => (why.to_string(), Vec::new()),
        Intent::Schedule => {
            let tasks = snap.tasks.clone();
            let enabled = tasks.iter().filter(|task| task.enabled).count();
            (
                format!(
                    "我读了本机的任务计划，共 {} 项，其中 {enabled} 项启用。",
                    tasks.len()
                ),
                vec![card(registry::TASK_LIST, "任务列表", task_rows(&tasks))],
            )
        }
    };
    AgentTurn::text(Mode::Local, None, Outcome::Answered, reply).with_results(results)
}

/// 撤销上一次修改：用后端留下的旧值生成一份反向的 `task.update` 计划。
/// 仍然先出计划、等用户确认，确认后走同一条保存与回读核对路径；审计里记成普通修改。
fn undo_turn(
    state: &AppState,
    mem: &AgentState,
    cfg: &AppConfig,
    snap: &Snapshot,
    session: &str,
    text: &str,
    record: UndoRecord,
) -> AgentTurn {
    let Some(task) = snap.tasks.iter().find(|task| task.id == record.task_id) else {
        return AgentTurn::text(
            Mode::Local,
            None,
            Outcome::Answered,
            format!(
                "找不到「{}」，它可能已经被删除，没法撤销。",
                record.task_name
            ),
        );
    };
    let args = TaskUpdateArgs {
        task_ref: task.reference.clone(),
        name: record.name.clone(),
        times: record.times.clone(),
        weekdays: record.weekdays.clone(),
        jitter_mins: record.jitter_mins,
        account_refs: record.account_refs.clone(),
        inferred: Vec::new(),
        task_id: Some(task.id.clone()),
    };
    let base_plan = plan_for_update(snap, task, &args);
    let ready = base_plan.missing.is_empty() && base_plan.issues.is_empty();
    let scope = Call {
        state,
        mem,
        cfg,
        snap,
        session,
        user_text: text,
        model: "",
        reply: None,
    };
    let mut turn = stage_plan_with(&scope, base_plan, Vec::new(), Mode::Local, true);
    // 撤销计划的目标写清楚，计划卡和确认后的结果才不会看起来像又一次「修改」；
    // 已登记的计划也要同步改，确认时用到的仍是同一份文案
    let goal = format!("撤销对「{}」的上一次修改", task.name);
    if let Some(plan) = turn.plan.as_mut() {
        plan.goal = goal.clone();
    }
    mem.retitle_plan(
        &turn
            .plan
            .as_ref()
            .map(|plan| plan.id.clone())
            .unwrap_or_default(),
        &goal,
    );
    if !ready {
        turn.reply = Some("现在没有可以撤销的改动，或者任务已经变了，没法撤销上一次修改。".into());
    }
    turn
}

/// 对正在处理的计划补字段或改字段：回填同一份计划，重新校验。
fn patch_turn(
    mem: &AgentState,
    cfg: &AppConfig,
    snap: &Snapshot,
    pending: Pending,
    text: &str,
) -> AgentTurn {
    let base = AgentTurn {
        mode: pending.mode,
        model: pending.model.clone(),
        outcome: Outcome::NeedInput,
        reply: None,
        results: Vec::new(),
        plan: Some(pending.plan.clone()),
        progress: Vec::new(),
        notice: None,
        quota: None,
    };
    let patch = local_rules::parse_draft(text);
    if let Some(why) = patch.unsupported {
        return AgentTurn {
            reply: Some(format!("{why}。")),
            ..base
        };
    }
    if patch.accounts.is_empty() && patch.times.is_empty() && patch.days.is_none() {
        return AgentTurn {
            reply: Some(
                "没听懂要改哪一项。可以直接说时间（例如「改成 10 点」）、星期（例如「周末」）或账号（例如「备用账号」）。"
                    .into(),
            ),
            ..base
        };
    }
    let mut args: TaskCreateArgs = match serde_json::from_value(pending.plan.args.clone()) {
        Ok(args) => args,
        Err(_) => {
            return AgentTurn {
                reply: Some("这份计划已经处理过，请重新整理一份。".into()),
                ..planned_turn(
                    pending.mode,
                    pending.model.clone(),
                    pending.plan.clone(),
                    None,
                )
            };
        }
    };
    if !patch.times.is_empty() {
        // 这一句只补了钟点、没说时段时，沿用计划里原来的时段（「晚上十点」→「改成十一点」）
        let carry = args
            .times
            .iter()
            .filter_map(|time| time.split(':').next())
            .filter_map(|hour| hour.parse::<u32>().ok())
            .find(|hour| *hour >= 12)
            .and_then(local_rules::carry_period);
        args.times = local_rules::parse_times_with(text, carry);
        if args.times.is_empty() {
            args.times = patch.times;
        }
        args.inferred.retain(|field| !same_field(field, "times"));
    }
    if let Some(days) = patch.days {
        args.weekdays = days.days;
        args.inferred.retain(|field| !same_field(field, "weekdays"));
    }
    let refs = local_rules::account_references(&patch.accounts, &snap.accounts);
    if !refs.is_empty() {
        args.account_refs = refs;
        args.inferred
            .retain(|field| !same_field(field, "account_refs"));
    }
    let (mut plan, account_ids) =
        plan_from_args(cfg, snap, &args, &pending.plan.goal, &pending.plan.id);
    // 有效期沿用登记时定的那一刻，改字段不续期
    plan.expires_at = pending.plan.expires_at;
    mem.restage(plan.clone(), account_ids);
    planned_turn(pending.mode, pending.model, plan, None)
}
