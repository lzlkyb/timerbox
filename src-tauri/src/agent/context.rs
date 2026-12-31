//! 发给模型的上下文：只投影完成当前任务所需的最少数据，并逐项脱敏。
//!
//! 这一层是「密码、令牌、浏览器会话、完整日志不进入模型上下文」的唯一出口：
//! 运行时只把这里产出的结构拼进消息，绝不序列化整份 `AppConfig` 或云端状态。
//! 给界面的结果卡也从同一份投影生成，卡片上的数据和模型看到的一致。

use chrono::{DateTime, Datelike, Local};
use serde::Serialize;
use serde_json::{Value, json};

use crate::commands::CloudView;
use crate::config::{self, AppConfig, TaskSpec};
use crate::run_log::RunRecord;
use crate::scheduler;

/// 一次最多带几条账号结果、多长的云端错误说明。
const MAX_RUN_RESULTS: usize = 6;
const MAX_ERROR_CHARS: usize = 160;
/// 系统提示里最多逐项列出多少任务和账号。超出的只给总数，模型要用时再调工具查——
/// 不然每一轮请求都带着整份任务表。
const MAX_CONTEXT_TASKS: usize = 10;
const MAX_CONTEXT_ACCOUNTS: usize = 8;
const WEEKDAY_LABEL: [&str; 7] = ["日", "一", "二", "三", "四", "五", "六"];

pub fn account_ref(index: usize) -> String {
    format!("账号{}", index + 1)
}

pub fn task_ref(index: usize) -> String {
    format!("t{}", index + 1)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    /// 给模型用的别名，如「账号1」；真实 id 不出后端
    pub reference: String,
    /// 脱敏后的账号名
    pub label: String,
    pub enabled: bool,
    pub has_password: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskView {
    /// 短引用，如「t1」
    pub reference: String,
    pub id: String,
    pub name: String,
    pub kind: String,
    pub label: String,
    pub enabled: bool,
    /// 本机 / 云端
    pub location: String,
    pub times: Vec<String>,
    pub weekdays: Vec<u32>,
    pub jitter_mins: u32,
    pub next_run: String,
    /// 刷步任务绑定的账号别名
    pub account: Option<String>,
}

pub struct Snapshot {
    /// 系统提示：角色、规则和本轮上下文
    pub system: String,
    pub accounts: Vec<AccountView>,
    /// 与 `accounts` 一一对应的真实 id。只在后端把别名换回 id，不进模型上下文
    account_ids: Vec<String>,
    pub tasks: Vec<TaskView>,
    pub selected_id: Option<String>,
    pub selected_run: Option<RunView>,
}

impl Snapshot {
    /// 别名 → 账号 id。别名不存在时返回 `None`，调用方不能退而求其次。
    pub fn account_id(&self, reference: &str) -> Option<&str> {
        let reference = reference.trim();
        let index = self
            .accounts
            .iter()
            .position(|a| a.reference == reference)?;
        self.account_ids.get(index).map(String::as_str)
    }
}

const ROLE_RULES: &str = "你是 TimerBox 的 AI 管家「盒仔玥玥」，一位细心、可靠的伙伴：帮用户了解软件、查询数据，并在用户确认后帮助创建、修改或立即执行任务。
规则：
1. 只能调用提供的工具，不能编造任务、账号、授权或执行结果。回答必须以工具返回的数据为依据，并说明数据是刚刚读取的。
2. 创建任务前先确认账号、执行时间和星期。缺少关键字段时只追问一个最关键的问题，不要猜；信息齐全后调用 task.create。它只生成计划，用户确认后才会真正创建。
3. 用户补充或修改时，带上完整的参数重新调用 task.create。账号用「账号N」别名引用，任务用「tN」引用，与上下文一致。
4. 时间表只按星期重复。一次性时间（如「明天跑一次」「下周三跑」）、指定开始日期、法定节假日、步数目标这类目前不支持的要求，要直接说明暂不支持，不要转换成每天重复，也不要替用户决定。用户说的是相对日期时，可以告诉它对应星期几。
5. 用户要修改已有任务（时间、星期、随机延迟、名称、刷步绑定账号）或立即执行一次时：先用 task.list 或 task.get 确认是哪一项，再调用 task.update 或 task.run 生成计划；只传要改的字段，修改前先展示现有值。执行和修改都只在用户确认后才发生，绝不能声称已经执行或已经保存。
6. 任务暂停/恢复、复制和删除已可用：暂停/恢复、复制会生成确认计划，删除必须连续确认两次；执行位置、签到授权、凭据和云端高影响操作仍需走专用入口，不能代替用户登录或处理密码令牌。
7. 用简体中文回答，先说结论再说下一步，简短直接：一次不超过 4 句话、120 个字。要列多项数据时调用工具，由结果卡展示，正文只说结论。
8. 只用纯文本，不用 Markdown：不写标题、星号、反引号、表格和列表符号，不用表情符号。";

pub fn page_label(page: &str) -> &'static str {
    match page {
        "accounts" => "账号",
        "logs" => "执行日志",
        "settings" => "设置",
        "cloud" => "云端",
        _ => "任务计划",
    }
}

/// 从配置生成某一任务的投影。
pub fn task_view(cfg: &AppConfig, index: usize, next_runs: &[(String, Option<i64>)]) -> TaskView {
    let task = &cfg.tasks[index];
    let account = match &task.spec {
        TaskSpec::ZeppStep { account_id, .. } => cfg
            .accounts
            .iter()
            .position(|a| a.id == account_id.trim())
            .map(account_ref),
        _ => None,
    };
    let next_run = if !task.enabled {
        "已暂停".to_string()
    } else if task.cloud {
        "由云端执行".to_string()
    } else {
        match next_runs.iter().find(|(id, _)| id == &task.id) {
            Some((_, ts)) => scheduler::next_run_label(*ts),
            // 不在这台电脑的时间表上：账号不可用，或签到任务还在等授权
            None => "未进入本机时间表（账号不可用或等待授权）".to_string(),
        }
    };
    TaskView {
        reference: task_ref(index),
        id: task.id.clone(),
        name: task.name.clone(),
        kind: task.spec.kind_id().to_string(),
        label: task.spec.label().to_string(),
        enabled: task.enabled,
        location: if task.cloud { "云端" } else { "本机" }.to_string(),
        times: task.schedule.times.clone(),
        weekdays: task.schedule.weekdays.clone(),
        jitter_mins: task.schedule.jitter_mins,
        next_run,
        account,
    }
}

/// 读一份配置快照，生成系统提示和引用表。`mention` 是最近的对话加上这一句：任务多时
/// 靠它挑出与当前对话有关的那几项，其余的只给总数。
pub fn build(
    cfg: &AppConfig,
    next_runs: &[(String, Option<i64>)],
    page: &str,
    now: DateTime<Local>,
    mention: &str,
) -> Snapshot {
    let accounts: Vec<AccountView> = cfg
        .accounts
        .iter()
        .enumerate()
        .map(|(index, account)| AccountView {
            reference: account_ref(index),
            label: config::mask_user(&account.user),
            enabled: account.enabled,
            has_password: !account.password.is_empty(),
        })
        .collect();
    let tasks: Vec<TaskView> = (0..cfg.tasks.len())
        .map(|index| task_view(cfg, index, next_runs))
        .collect();
    // 账号和任务多的时候，系统提示只列一部分：启用的账号、与对话有关的任务。
    // 工具返回的仍然是完整列表，引用表也不变，所以短引用始终对得上
    let listed_accounts: Vec<AccountView> = accounts
        .iter()
        .filter(|account| account.enabled)
        .chain(accounts.iter().filter(|account| !account.enabled))
        .take(MAX_CONTEXT_ACCOUNTS)
        .cloned()
        .collect();
    let listed_tasks = relevant_tasks(&tasks, mention, MAX_CONTEXT_TASKS);
    let weekday = WEEKDAY_LABEL[now.weekday().num_days_from_sunday() as usize];
    // 模型只用短引用：真实任务 id 不进上下文，留在引用表里给后端换算
    let mut context = json!({
        "当前页面": page_label(page),
        "当前时间": format!("{} 周{}", now.format("%Y-%m-%d %H:%M"), weekday),
        "时区": iana_time_zone::get_timezone().unwrap_or_default(),
        "账号": listed_accounts,
        "任务": for_model(&listed_tasks, &["id"]),
        "可创建的任务类型": ["zepp-step（刷步）"],
    });
    if listed_accounts.len() < accounts.len() {
        context["账号总数"] = json!(accounts.len());
    }
    if listed_tasks.len() < tasks.len() {
        context["任务总数"] = json!(tasks.len());
        context["任务列表说明"] = json!(format!(
            "任务较多，这里只列出对话里提到或启用的 {} 项；完整列表请用 task.list 查",
            listed_tasks.len()
        ));
    }
    Snapshot {
        system: format!(
            "{ROLE_RULES}\n\n以下是刚刚从本机读取的上下文（JSON，账号已脱敏）：\n{context}"
        ),
        account_ids: cfg.accounts.iter().map(|a| a.id.clone()).collect(),
        accounts,
        tasks,
        selected_id: None,
        selected_run: None,
    }
}

/// 任务多时挑出要逐项列进系统提示的：对话里提到名字或短引用的先来，其次是启用的。
fn relevant_tasks(tasks: &[TaskView], mention: &str, max: usize) -> Vec<TaskView> {
    let hay = mention.to_lowercase();
    let mentioned = |task: &TaskView| {
        let name = task.name.trim().to_lowercase();
        (!name.is_empty() && hay.contains(&name))
            || hay.match_indices(&task.reference).any(|(at, _)| {
                let before = hay[..at].chars().next_back();
                let after = hay[at + task.reference.len()..].chars().next();
                !before.is_some_and(|c| c.is_ascii_alphanumeric())
                    && !after.is_some_and(|c| c.is_ascii_alphanumeric())
            })
    };
    let mut picked: Vec<TaskView> = Vec::new();
    for task in tasks
        .iter()
        .filter(|task| mentioned(task))
        .chain(tasks.iter().filter(|task| task.enabled))
        .chain(tasks)
    {
        if !picked.iter().any(|known| known.id == task.id) {
            picked.push(task.clone());
        }
        if picked.len() == max {
            break;
        }
    }
    picked
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunResultView {
    pub account: String,
    pub success: bool,
    pub skipped: bool,
    /// 结果类别的短码：ok / skipped / login / auth / device / query / submit / readback / uncertain / other
    pub code: &'static str,
    /// 类别说明。只有本程序写的那一句，站点返回的原文不进这里
    pub summary: &'static str,
    /// 站点返回的 HTTP 状态码，只是个数字
    pub http: Option<u16>,
    /// 本次写入的步数
    pub step: Option<u32>,
    /// 回读到的步数
    pub cloud_step: Option<u64>,
}

impl RunResultView {
    /// 卡片上的一句：类别，有状态码就带上
    pub fn describe(&self) -> String {
        match self.http {
            Some(http) => format!("{}（HTTP {http}）", self.summary),
            None => self.summary.to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunView {
    pub id: String,
    pub time: String,
    pub task_id: String,
    pub task_name: String,
    pub trigger: String,
    pub success: usize,
    pub failed: usize,
    pub results: Vec<RunResultView>,
    /// 签到记录的结论；刷步记录没有
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checkin: Option<Value>,
}

/// 记录里每条结果的原文是「本程序写的一句 + 站点返回的原文」，原文可能是整段响应体
/// （`客户端登录失败: {…}`）、带参数的地址或 HTTP 403 后面的响应。方案规定站点返回不进
/// 模型上下文，所以只认开头那一句，归到固定的几类里；认不出的算 other，原文一律不带。
fn classify(message: &str) -> (&'static str, &'static str) {
    const KINDS: &[(&str, &str, &str)] = &[
        ("已跳过：", "skipped", "已跳过"),
        ("登录失败", "login", "登录失败"),
        ("重新登录失败", "login", "登录失败"),
        ("需要重新授权", "auth", "云端要求重新授权"),
        ("账号未绑定任何设备", "device", "账号未绑定设备"),
        ("未取得绑定设备", "device", "未取得绑定设备"),
        ("指定设备", "device", "指定的设备不在已绑定列表"),
        ("添加测试设备失败", "device", "绑定测试设备失败"),
        ("测试设备未被服务端确认启用", "device", "测试设备未启用"),
        ("查询设备失败", "query", "查询设备失败"),
        ("查询设备列表失败", "query", "查询设备失败"),
        ("提交步数失败", "submit", "提交步数失败"),
        ("云端执行成功", "ok", "云端执行成功"),
        ("云端回查", "ok", "云端回查：今天已经处理过"),
        ("云端执行失败", "submit", "云端执行失败"),
        ("结果待核实", "uncertain", "结果待核实，需要人工核对"),
    ];
    if let Some(rest) = message.strip_prefix("写入 ") {
        return if rest.contains("对不上，按失败处理") {
            ("readback", "写入后回读对不上")
        } else if rest.contains("但回读失败") {
            ("readback", "写入后回读失败")
        } else if rest.contains("回读校验通过") {
            ("ok", "写入成功，回读校验通过")
        } else {
            ("ok", "写入成功")
        };
    }
    for (prefix, code, summary) in KINDS {
        if message.starts_with(prefix) {
            return (code, summary);
        }
    }
    ("other", "未归类的结果")
}

/// 报错里站点返回的状态码：认 `HTTP 401` 这样的片段，只带走数字。
fn http_status(message: &str) -> Option<u16> {
    let mut rest = message;
    while let Some(at) = rest.find("HTTP ") {
        rest = &rest[at + 5..];
        if let Some(code) = rest.get(..3).and_then(|digits| digits.parse().ok())
            && !rest[3..].starts_with(|c: char| c.is_ascii_digit())
        {
            return Some(code);
        }
    }
    None
}

/// 记录里的账号本来就是脱敏过的（`138****0000`），或者是「Zepp 账号」这样的占位。这两种
/// 原样带出去：再脱敏一次会和上下文里的账号对不上。像账号名的才脱敏。
fn mask_label(text: &str) -> String {
    if text.contains("***") || text.chars().any(char::is_whitespace) {
        text.to_string()
    } else {
        config::mask_user(text)
    }
}

/// 执行记录的投影：账号脱敏，每条结果只留类别、状态码和步数，不带站点返回的原文。
pub fn run_views(records: &[RunRecord], limit: usize) -> Vec<RunView> {
    records
        .iter()
        .take(limit)
        .map(|record| RunView {
            id: record.id.clone(),
            time: record.time.clone(),
            task_id: record.task_id.clone(),
            task_name: record.task_name.clone(),
            trigger: record.trigger.clone(),
            success: record.success,
            failed: record.failed,
            results: record
                .results
                .iter()
                .take(MAX_RUN_RESULTS)
                .map(|result| {
                    let (code, summary) = classify(&result.message);
                    RunResultView {
                        account: mask_label(&result.user),
                        success: result.success,
                        skipped: result.skipped,
                        code,
                        summary,
                        http: http_status(&result.message),
                        step: result.step,
                        cloud_step: result.cloud_step,
                    }
                })
                .collect(),
            // 签到结论只留类别。结论里的回执、证据和原因带着站点原文
            // （「回执字段 … 已返回（官网提示：…）」），和刷步的失败原因一样不出本机
            checkin: record.checkin.as_ref().map(|checkin| {
                json!({
                    "site": checkin.site,
                    "account": mask_label(&checkin.account),
                    "businessDay": checkin.business_day,
                    "outcome": checkin.outcome.label(),
                })
            }),
        })
        .collect()
}

/// 给模型的那一份去掉真实 id：模型只用短引用，id 留在后端换算。
pub fn for_model<T: Serialize>(value: &T, drop: &[&str]) -> Value {
    fn strip(mut value: Value, drop: &[&str]) -> Value {
        match &mut value {
            Value::Object(object) => {
                for key in drop {
                    object.remove(*key);
                }
            }
            Value::Array(items) => {
                for item in items {
                    *item = strip(std::mem::take(item), drop);
                }
            }
            _ => {}
        }
        value
    }
    strip(serde_json::to_value(value).unwrap_or(Value::Null), drop)
}

/// 应用状态的投影：只留结论，不带逐账号结果（里面有账号名）。
pub fn status_view(snapshot: &Value) -> Value {
    let last = snapshot["last"].as_object().map(|last| {
        json!({
            "time": last["time"],
            "taskName": last["taskName"],
            "success": last["success"],
            "failed": last["failed"],
        })
    });
    let running = snapshot["running"]
        .as_object()
        .map(|running| json!({ "taskName": running["taskName"], "kind": running["kind"] }));
    let binding = snapshot["binding"]
        .as_object()
        .map(|binding| json!({ "site": binding["site"], "reauth": binding["reauth"] }));
    json!({
        "nextRun": snapshot["next_run"],
        "running": running,
        "binding": binding,
        "unverifiedCount": snapshot["unverified"].as_array().map(Vec::len),
        // 配置提示里带着本机路径（留档文件、找回的旧配置），路径里有 Windows 用户名：
        // 模型只需要知道出了哪类事
        "configNotes": snapshot["config_notes"]
            .as_array()
            .map(|notes| notes
                .iter()
                .filter_map(Value::as_str)
                .map(|note| plain_error(&without_paths(note)))
                .collect::<Vec<_>>())
            .unwrap_or_default(),
        "configReadonly": snapshot["config_readonly"],
        "last": last,
    })
}

/// 云端状态的投影：地址、邮箱和令牌都不发。
pub fn cloud_view(view: &CloudView) -> Value {
    json!({
        "paired": view.paired,
        "loggedIn": view.logged_in,
        "deviceName": view.device_name,
        "lastSync": view.last_sync,
        "lastError": plain_error(&view.last_error),
        "credError": plain_error(&view.cred_error),
        "insecure": view.insecure,
        "cloudTaskCount": view.creds.len(),
    })
}

/// 云端错误的说明：去掉地址再截短。
fn plain_error(text: &str) -> String {
    let plain = without_urls(text);
    let mut chars = plain.chars();
    let head: String = chars.by_ref().take(MAX_ERROR_CHARS).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

/// 把 `https://…` 这样的地址换成「服务器地址」。网络库报错时常把整条请求地址带出来
/// （`… for url (https://…)：连接被拒绝`），自己搭服务器的人不一定希望它出现在
/// 发给模型的上下文里；云端设置页上照常显示完整的说明。
fn without_urls(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut search = 0;
    while let Some(at) = text[search..].find("://") {
        let sep = search + at;
        // 协议名在 `://` 前面
        let mut start = sep;
        while start > copied {
            let prev = bytes[start - 1];
            if prev.is_ascii_alphanumeric() || matches!(prev, b'+' | b'-' | b'.') {
                start -= 1;
            } else {
                break;
            }
        }
        // 地址到空白、引号、括号或第一个非 ASCII 字符为止
        let mut end = sep + 3;
        while end < bytes.len() {
            let byte = bytes[end];
            if byte.is_ascii_graphic() && !matches!(byte, b'"' | b'\'' | b')' | b']' | b'>') {
                end += 1;
            } else {
                break;
            }
        }
        out.push_str(&text[copied..start]);
        out.push_str("服务器地址");
        copied = end;
        search = end;
    }
    out.push_str(&text[copied..]);
    out
}

/// 把 `C:\Users\…\x.dat` 这样的本机路径换成「某文件」：路径里有 Windows 用户名，
/// 而模型只需要知道「有一份留档」，不需要知道它在哪。认盘符、共享路径和类 Unix 路径；
/// 单独的斜杠不算（12/20、and/or 不是路径）。
fn without_paths(text: &str) -> String {
    /// 路径到这里为止
    fn stops(c: char) -> bool {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\''
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | '<'
                    | '>'
                    | ','
                    | '，'
                    | '。'
                    | '；'
                    | '：'
                    | '、'
                    | '（'
                    | '）'
                    | '「'
                    | '」'
                    | '“'
                    | '”'
            )
    }
    let chars: Vec<char> = text.chars().collect();
    // 每个字符在原串里的起始字节，最后多一个总长度
    let mut offsets = Vec::with_capacity(chars.len() + 1);
    let mut at = 0;
    for c in &chars {
        offsets.push(at);
        at += c.len_utf8();
    }
    offsets.push(at);
    let mut out = String::with_capacity(text.len());
    // 原串里已经写进 out 的字符位置
    let mut copied = 0;
    let mut i = 0;
    while i < chars.len() {
        let end = i + chars[i..]
            .iter()
            .position(|c| stops(*c))
            .unwrap_or(chars.len() - i);
        let path_start = if chars[i].is_ascii_alphabetic()
            && chars.get(i + 1) == Some(&':')
            && matches!(chars.get(i + 2), Some('\\') | Some('/'))
        {
            // 盘符：C:\ 或 C:/
            true
        } else if chars[i] == '\\' && chars.get(i + 1) == Some(&'\\') {
            // 共享路径：\\server\share
            true
        } else if chars[i] == '/' && !chars[..i].last().is_some_and(|c| c.is_ascii_alphanumeric()) {
            chars[i + 1..end].contains(&'/')
        } else {
            false
        };
        if !path_start {
            i += 1;
            continue;
        }
        // 句末的英文句点不属于路径（「…x.dat. Please」）
        let end = if end > i + 1 && chars[end - 1] == '.' {
            end - 1
        } else {
            end
        };
        out.push_str(&text[offsets[copied]..offsets[i]]);
        out.push_str("某文件");
        copied = end;
        i = end;
    }
    out.push_str(&text[offsets[copied]..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    /// 站点原文的标记：它一个字符都不能进模型上下文
    const SENTINEL: &str = "SENTINEL-SITE-TEXT";

    fn fixture() -> (AppConfig, String, String) {
        let password = "pw-SENTINEL-PASSWORD";
        let user = "13800138000";
        let cfg = AppConfig {
            accounts: vec![config::Account {
                id: "acc-sentinel-id".into(),
                user: user.into(),
                password: password.into(),
                enabled: true,
            }],
            tasks: vec![config::TaskConfig {
                id: "zepp-step-sentinel".into(),
                name: "每日刷步".into(),
                enabled: true,
                cloud: false,
                schedule: config::Schedule {
                    times: vec!["08:30".into()],
                    weekdays: vec![1, 2, 3, 4, 5],
                    jitter_mins: 10,
                },
                spec: TaskSpec::ZeppStep {
                    account_id: "acc-sentinel-id".into(),
                    step: config::StepSettings::default(),
                },
            }],
            ..AppConfig::default()
        };
        (cfg, password.to_string(), user.to_string())
    }

    /// 模型上下文里不能出现密码、完整账号名和真实 id——这是方案的安全底线。
    #[test]
    fn model_context_carries_no_password_full_account_or_real_id() {
        let (cfg, password, user) = fixture();
        let snap = build(&cfg, &[], "plan", Local::now(), "");
        for secret in [
            password.as_str(),
            user.as_str(),
            "acc-sentinel-id",
            "zepp-step-sentinel",
        ] {
            assert!(!snap.system.contains(secret), "上下文泄露了：{secret}");
        }
        assert!(snap.system.contains("账号1"));
        assert!(
            snap.system.contains(&config::mask_user(&user)),
            "账号应以脱敏形式出现"
        );
        assert!(snap.system.contains("\"reference\":\"t1\""), "任务用短引用");
        // 引用表能把别名换回真实 id，这一步只留在后端
        assert_eq!(snap.account_id("账号1"), Some("acc-sentinel-id"));
        // 别名换不出不存在账号的 id
        assert_eq!(snap.account_id("账号9"), None);
    }

    #[test]
    fn task_view_explains_why_a_task_has_no_local_next_run() {
        let (mut cfg, _, _) = fixture();
        let paused = task_view(&cfg, 0, &[]);
        assert_eq!(paused.next_run, "未进入本机时间表（账号不可用或等待授权）");
        cfg.tasks[0].enabled = false;
        assert_eq!(task_view(&cfg, 0, &[]).next_run, "已暂停");
        cfg.tasks[0].enabled = true;
        cfg.tasks[0].cloud = true;
        assert_eq!(task_view(&cfg, 0, &[]).next_run, "由云端执行");
    }

    /// 执行记录的失败原因带着站点的原始返回：整段响应体、带参数的地址、HTTP 403 后面的
    /// 响应。模型只需要知道「登录失败」，原文一个字都不能进投影。
    #[test]
    fn run_views_carry_categories_not_site_text() {
        const BODY: &str = "SENTINEL-SITE-BODY {\"result\":\"error\",\"token\":\"SENTINEL-TOKEN\"}";
        let result = |user: &str, success: bool, message: &str| crate::runner::AccountResult {
            user: user.into(),
            success,
            step: None,
            cloud_step: None,
            reading: None,
            device: String::new(),
            message: message.into(),
            elapsed_ms: 1,
            from_cache: false,
            skipped: false,
        };
        let mut readback = result(
            "138****0000",
            false,
            "写入 8000 步，回读为 6500 步：对不上，按失败处理（可能被其它数据源覆盖）",
        );
        readback.step = Some(8000);
        readback.cloud_step = Some(6500);
        let mut skipped = result(
            "138****0000",
            true,
            "已跳过：距上次成功写入仅 30 分钟（最小间隔 60 分钟），本次跳过",
        );
        skipped.skipped = true;
        let record = RunRecord {
            id: "r1".into(),
            time: "2026-12-19 08:30:00".into(),
            trigger: "定时".into(),
            task_id: "zepp-step-1".into(),
            task_name: "每日刷步".into(),
            connection_id: None,
            binding_id: None,
            results: vec![
                result(
                    "13800138000",
                    false,
                    &format!("登录失败: 客户端登录失败: {BODY}"),
                ),
                result(
                    "13800138000",
                    false,
                    "登录失败: 登录异常: HTTP 401 Unauthorized",
                ),
                result("138****0000", true, "写入 8000 步 [success] · 回读校验通过"),
                readback,
                result(
                    "13800138000",
                    false,
                    &format!("查询设备失败: 查询设备列表失败: {BODY}"),
                ),
                skipped,
                result(
                    "Zepp 账号",
                    false,
                    &format!("添加测试设备失败：HTTP 403 {BODY}"),
                ),
            ],
            success: 0,
            failed: 1,
            system_event: None,
            checkin: None,
        };
        // 云端记录里写的是「Zepp 账号」这样的占位，不是账号名：原样保留
        let placeholder = RunRecord {
            results: vec![result(
                "Zepp 账号",
                false,
                &format!("添加测试设备失败：HTTP 403 {BODY}"),
            )],
            ..record.clone()
        };
        let views = run_views(&[record], 10);
        let json = serde_json::to_string(&views).unwrap();
        assert!(!json.contains("SENTINEL"), "站点返回进了投影：{json}");
        assert!(!json.contains("13800138000"), "完整账号不能进模型上下文");
        let results = &views[0].results;
        assert_eq!(results.len(), MAX_RUN_RESULTS, "一次最多带这么多条");
        assert_eq!((results[0].code, results[0].summary), ("login", "登录失败"));
        assert_eq!(results[1].describe(), "登录失败（HTTP 401）");
        assert_eq!(
            results[2].account, "138****0000",
            "记录里已经脱敏过的账号不再脱一次，要和上下文里的对得上"
        );
        assert_eq!((results[2].code, results[2].success), ("ok", true));
        assert_eq!(results[3].code, "readback");
        assert_eq!(
            (results[3].step, results[3].cloud_step),
            (Some(8000), Some(6500))
        );
        assert_eq!(results[4].code, "query");
        assert_eq!((results[5].code, results[5].skipped), ("skipped", true));

        let view = &run_views(&[placeholder], 10)[0];
        assert_eq!(view.results[0].account, "Zepp 账号");
        assert_eq!(view.results[0].describe(), "绑定测试设备失败（HTTP 403）");
    }

    #[test]
    fn cloud_errors_lose_their_address_but_keep_the_reason() {
        assert_eq!(
            without_urls(
                "请求云端失败: error sending request for url \
                 (https://me:secret@box.example.com:8443/api/device/heartbeat): 连接被拒绝"
            ),
            "请求云端失败: error sending request for url (服务器地址): 连接被拒绝"
        );
        // 地址后面直接跟中文，到第一个非 ASCII 字符为止
        assert_eq!(
            without_urls("连不上 https://自建服务器。请检查网络"),
            "连不上 服务器地址自建服务器。请检查网络"
        );
        assert_eq!(
            without_urls("连不上云端，请检查地址与网络"),
            "连不上云端，请检查地址与网络"
        );
        let long = plain_error(&format!("云端返回 HTTP 500 {}", "x".repeat(300)));
        assert_eq!(long.chars().count(), MAX_ERROR_CHARS + 1);
        assert!(long.ends_with('…'));
    }

    /// 配置提示里带着本机路径，路径里有 Windows 用户名。模型只要知道出了哪类事。
    #[test]
    fn local_paths_leave_the_config_notes() {
        assert_eq!(
            without_paths(
                "配置文件无法读取，已原样留档为 C:\\Users\\alice\\AppData\\Roaming\\TimerBox\\config.bad.json；当前使用默认配置"
            ),
            "配置文件无法读取，已原样留档为 某文件；当前使用默认配置"
        );
        assert_eq!(
            without_paths("已从 \\\\nas\\share\\config.dat 找回被旧版本留档的配置"),
            "已从 某文件 找回被旧版本留档的配置"
        );
        assert_eq!(
            without_paths("已从 /Users/alice/Library/x.dat 找回"),
            "已从 某文件 找回"
        );
        // 不是路径的斜杠原样保留
        assert_eq!(
            without_paths("12/20 与 and/or 都不是路径"),
            "12/20 与 and/or 都不是路径"
        );
        assert_eq!(without_paths("没有路径"), "没有路径");
    }

    /// 签到结论里的回执和证据是站点原文，进模型上下文的只有类别。
    #[test]
    fn checkin_conclusions_carry_only_their_label() {
        let record = RunRecord {
            id: "r1".into(),
            time: "2026-12-19 09:10:00".into(),
            trigger: "定时".into(),
            task_id: "checkin-1".into(),
            task_name: "AgentRouter".into(),
            connection_id: None,
            binding_id: None,
            results: Vec::new(),
            success: 0,
            failed: 0,
            system_event: None,
            checkin: Some(crate::checkin::CheckinResult {
                site: "agentrouter".into(),
                template_id: "agentrouter.daily-login".into(),
                template_version: 1,
                adapter_version: "1".into(),
                login_method: "github".into(),
                account: "138****0000".into(),
                business_day: "2026-12-19".into(),
                outcome: crate::checkin::CheckinOutcome::CheckedIn {
                    receipt: format!("回执字段 ok 已返回（官网提示：{SENTINEL}）"),
                },
                elapsed_ms: 1,
                balance: Default::default(),
                receipt_account_key: None,
                retry_after: None,
            }),
        };
        let json = serde_json::to_string(&run_views(&[record], 10)).unwrap();
        assert!(!json.contains(SENTINEL), "站点原文进了投影：{json}");
        assert!(json.contains("签到成功"), "{json}");
    }

    #[test]
    fn weekday_is_written_in_chinese() {
        let (cfg, _, _) = fixture();
        // 2026-12-20 是周日
        let now = Local
            .with_ymd_and_hms(2026, 12, 20, 9, 0, 0)
            .single()
            .unwrap();
        let snap = build(&cfg, &[], "plan", now, "");
        assert!(
            snap.system.contains("2026-12-20 09:00 周日"),
            "{}",
            snap.system
        );
    }

    /// 任务多的时候不把整份任务表塞进每一轮请求：提到过的和启用的优先，
    /// 其余的只给总数，模型要用再查。
    #[test]
    fn many_tasks_are_summarized_not_listed() {
        let (mut cfg, _, _) = fixture();
        cfg.tasks = (0..30)
            .map(|n| {
                let mut task = cfg.tasks[0].clone();
                task.id = format!("zepp-step-{n}");
                task.name = format!("任务{n}");
                task.enabled = n % 2 == 0;
                task
            })
            .collect();
        let snap = build(&cfg, &[], "plan", Local::now(), "帮我看看任务7");
        assert!(snap.system.contains("\"任务总数\":30"), "{}", snap.system);
        assert!(snap.system.contains("任务7"), "对话里提到的任务要列出来");
        assert!(
            snap.system.contains("完整列表请用 task.list 查"),
            "要说明还有没列出的"
        );
        // 系统提示里逐项列出的不超过上限
        assert!(snap.system.matches("\"reference\":\"t").count() <= MAX_CONTEXT_TASKS);
        // 引用表仍然是完整的：短引用始终换得回真实 id
        assert_eq!(snap.tasks.len(), 30);
        assert_eq!(snap.account_id("账号1"), Some("acc-sentinel-id"));
    }
}
