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
                return Ok(cancelled_turn(
                    Mode::Model,
                    "按你的要求停下了。".into(),
                    failed.results,
                ));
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
                }
            };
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
    }
}

/// 模型这一轮没走完。带着已经拿到的结果卡，调用方决定是保留结果还是整句交给本地规则。
struct TurnFailed {
    error: model::ModelError,
    model: String,
    results: Vec<AgentResultCard>,
    cancelled: bool,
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
            let turn = cancelled_turn(Mode::Model, why.into(), results);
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
        let response = match client.complete(&request) {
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
                });
            }
        };
        let raw = response.content.clone().unwrap_or_default();
        let response = if json_mode {
            model::parse_json_plan(&raw)
        } else {
            response
        };
        if response.tool_calls.is_empty() {
            let reply = response.content.unwrap_or_default();
            mem.remember(session, text, &reply);
            return Ok(
                AgentTurn::text(Mode::Model, Some(model_name), Outcome::Answered, reply)
                    .with_results(results),
            );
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
                    return Ok(turn.with_results(results));
                }
                ToolRun::Refused(reason) => {
                    answers.push(answer(tool, &json!({ "error": reason }), json_mode));
                }
            }
        }
        if mem.stopped(session) {
            mem.forget_stop(session);
            let turn = cancelled_turn(Mode::Model, "按你的要求停下了。".into(), results);
            mem.remember(session, text, turn.reply.as_deref().unwrap_or_default());
            return Ok(turn);
        }
        messages.extend(answers);
    }
    // 转了几轮还没结论：把已经读到的数据交给用户，不让模型继续绕
    Ok(AgentTurn::text(
        Mode::Model,
        Some(model_name),
        Outcome::Answered,
        "我查了几轮还没得出结论，先把读到的内容给你看。".into(),
    )
    .with_results(results))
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
            let needle = args.task_ref.trim();
            if needle.is_empty() {
                return ToolRun::Refused(
                    "没有说明要看哪一项任务。请用任务名或短引用（如 t1）".into(),
                );
            }
            // 优先精确匹配引用 / id，其次才是名字包含；名字命中多项时让模型说清楚，不猜第一个
            let task = if let Some(exact) = snap
                .tasks
                .iter()
                .find(|task| task.reference.eq_ignore_ascii_case(needle) || task.id == needle)
            {
                exact
            } else {
                let named: Vec<_> = snap
                    .tasks
                    .iter()
                    .filter(|task| task.name.contains(needle))
                    .collect();
                match named.len() {
                    0 => return ToolRun::Refused(format!("找不到「{needle}」对应的任务")),
                    1 => named[0],
                    count => {
                        let refs: Vec<String> = named
                            .iter()
                            .take(6)
                            .map(|task| format!("{}（{}）", task.name, task.reference))
                            .collect();
                        return ToolRun::Refused(format!(
                            "有 {count} 项任务的名字都包含「{needle}」：{}。请用编号（如 t1）或完整任务名再问一次",
                            refs.join("、")
                        ));
                    }
                }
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
        _ => ToolRun::Refused(format!("{name} 还不能通过这里执行")),
    }
}

/// 生成一份创建刷步任务的计划并登记。此时还没有写入任何东西，但「谁让 AI 发起了
/// 什么操作」要先进审计——之后有没有确认、结果如何，都接在这一条后面。
fn stage_plan(
    scope: &Call<'_>,
    mut plan: AgentPlan,
    account_ids: Vec<String>,
    mode: Mode,
) -> AgentTurn {
    plan.id = uuid::Uuid::new_v4().to_string();
    let model = (!scope.model.is_empty()).then(|| scope.model.to_string());
    let turn = planned_turn(mode, model.clone(), plan.clone(), scope.reply);
    record(scope.state, audit_time(), audit::Event::Created, &plan, "");
    scope.mem.stage(Pending {
        session: scope.session.to_string(),
        plan,
        account_ids,
        mode,
        model,
        created: Instant::now(),
        status: Status::Open,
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
        None if ready => "我整理好了一份计划，请检查后再确认。确认前不会创建任务。".into(),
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
            args: args.clone(),
        },
        account_ids,
    )
}

/// 用户在计划卡上改了字段：重新校验，更新同一份计划。不产生任何副作用。
pub fn preview(
    state: &AppState,
    mem: &AgentState,
    plan_id: &str,
    mut args: TaskCreateArgs,
) -> Result<AgentPlan, String> {
    let pending = mem.open(plan_id)?;
    // 用户亲手核对过的字段都算用户确认
    args.inferred.clear();
    let mention = mem.mention("", &pending.plan.goal);
    let (cfg, snap) = snapshot(state, "plan", &mention);
    let (plan, account_ids) = plan_from_args(&cfg, &snap, &args, &pending.plan.goal, plan_id);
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
pub fn confirm(state: &AppState, mem: &AgentState, plan_id: &str) -> Result<AgentTurn, String> {
    let pending = mem.begin(plan_id)?;
    record(
        state,
        audit_time(),
        audit::Event::Confirmed,
        &pending.plan,
        "",
    );
    let args = pending.plan.args.clone();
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
    };
    let turn = match saved {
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
    };
    mem.finish(plan_id);
    Ok(turn)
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
    // 有待处理的计划、这句话又不是在问别的：当成对这份计划的补充或修改
    if let Some(pending) = mem.pending_plan(session)
        && !matches!(
            intent,
            Intent::Runs | Intent::Cloud | Intent::Execute | Intent::Cannot(_)
        )
        && !local_rules::is_fresh_create(text)
        && !local_rules::is_query(text)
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
    let mut args = pending.plan.args.clone();
    if !patch.times.is_empty() {
        // 这一句只补了钟点、没说时段时，沿用计划里原来的时段（「晚上十点」→「改成十一点」）
        let carry = pending
            .plan
            .args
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
    let (plan, account_ids) =
        plan_from_args(cfg, snap, &args, &pending.plan.goal, &pending.plan.id);
    mem.restage(plan.clone(), account_ids);
    planned_turn(pending.mode, pending.model, plan, None)
}
