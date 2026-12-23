//! 本地规则：模型未配置、不可用，或用户关闭了数据发送时，用确定性的规则处理
//! 常见的时间、星期和账号表达。
//!
//! 规则判断不了的一律追问，不猜关键字段；做不到的请求直接说明做不到。
//! 识别的表达与设计稿 `design-prototype/task-flow/mockRuntime.ts` 一致。

use regex::Regex;
use std::sync::LazyLock;

use super::context::AccountView;

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("本地规则的正则应当合法")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Intent {
    /// 新建或修改任务
    Create,
    /// 失败、日志、授权
    Runs,
    Cloud,
    /// 对已有任务的修改
    Update,
    /// 立即执行：只在计划卡确认后触发
    Execute,
    /// 复制一项已有任务
    Duplicate,
    /// 高风险删除：必须经过两次确认
    Delete,
    /// 其它一律当作查安排
    Schedule,
    /// 当前规则不能处理的签到创建、执行位置切换等操作；直接说明做不到，
    /// 不硬套成「新建一个刷步任务」
    Cannot(&'static str),
}

/// 明确要执行：带了「立即、马上」这类词，或「执行一下」。不再接受「帮我、现在、直接」
/// 这种既可能是请求也可能是描述的引导词——「帮我创建一个每天跑的任务」就是这样被误判成
/// 执行请求的。
static EXECUTE: LazyLock<Regex> = LazyLock::new(|| {
    re(r"(?:立即|马上|赶紧|现在就)\s*(?:执行|运行|跑)|(?:执行|运行|跑)(?:一下|一次|全部|所有)")
});
static DUPLICATE: LazyLock<Regex> = LazyLock::new(|| re(r"复制|做个副本|再建一份"));
static DELETE: LazyLock<Regex> = LazyLock::new(|| re(r"删除|删掉|移除"));
/// 「执行主号的任务」这种没带「立即」的说法。后面必须紧跟对象：
/// 「创建一个每天 9 点执行的任务」里的「执行」后面跟的是「的」，不算
static EXECUTE_LOOSE: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?:执行|运行|跑)(?:一下|一次|全部|所有|主号|主账号|备用|刷步|任务)"));
static RUNS: LazyLock<Regex> = LazyLock::new(|| {
    re(r"失败|错误|日志|记录|异常|授权|没跑|没执行|没签|跑了吗|执行了吗|签到.*吗")
});
static CLOUD: LazyLock<Regex> = LazyLock::new(|| re(r"云端|同步|配对"));
/// 明确要新建一项任务的说法（区别于对现有草稿的修改）
static FRESH: LazyLock<Regex> = LazyLock::new(|| re(r"创建|新建|新增|建一个|建个|来一个|加一个"));
/// 只提到刷步、步数：可能是在建，也可能只是在问
static STEP: LazyLock<Regex> = LazyLock::new(|| re(r"刷步|步数"));
/// 像是在查、在看：这时候提到刷步不是要新建
static LOOKUP: LazyLock<Regex> =
    LazyLock::new(|| re(r"查|看看|看一下|搜|找|哪些|有什么|记录|日志|状态"));
/// 像是在提问：有待确认的计划时，这类话不当成对计划的修改
static QUERY: LazyLock<Regex> =
    LazyLock::new(|| re(r"今天|明天|昨天|哪些|有什么|为什么|怎么|是什么|记录|日志|状态"));
/// 时间表还表达不了的要求：一次性、法定节假日、步数目标。
/// 「今天」不在这里：它常作「今天开始每天九点」的起点，由 [`parse_draft`] 单独判断。
static UNSUPPORTED: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"明天|后天|大后天|下周|下星期|下礼拜|下个?月|一次|单次|只跑|节假日|法定|调休|节日|目标\s*\d|\d+(?:\.\d+)?\s*万|\d{4,}\s*步",
    )
});
/// 还没实现的其它任务操作。先认这些，再认创建，避免把管理请求误判为新建。
static CANNOT: LazyLock<Regex> = LazyLock::new(|| {
    re(r"签到|删除|删掉|移除|修改|改成|改一下|暂停|停用|启用|恢复|云端执行|在云端跑|切换.*云端")
});
const CANNOT_CHECKIN: &str =
    "签到任务暂时还不能通过对话创建或执行，请在任务卡里新建，或告诉我刷步任务";
const CANNOT_CHANGE: &str =
    "我可以暂停、恢复、复制或删除本机任务；执行位置和云端任务管理请在任务卡上操作";
const CANNOT_CLOUD_RUN: &str =
    "执行位置要在任务卡上切换，我还不能通过在云端执行；需要新建本机任务可以告诉我";

pub fn route(text: &str) -> Intent {
    let runs = RUNS.is_match(text);
    // 只有明确说「创建、新建」才压过执行；只提到「刷步」不算（「立即执行刷步任务」）
    let create = wants_create(text);
    // 「立即执行刷步任务」同时带了「刷步」：先认执行，再认记录、云端、创建。
    // 但明确说要新建的时候（「帮我创建一个每天跑的任务」），创建优先于执行
    if (EXECUTE.is_match(text) || (!runs && EXECUTE_LOOSE.is_match(text))) && !FRESH.is_match(text)
    {
        Intent::Execute
    } else if runs {
        Intent::Runs
    } else if DELETE.is_match(text) && !QUERY.is_match(text) {
        Intent::Delete
    } else if DUPLICATE.is_match(text) {
        Intent::Duplicate
    } else if CHANGE_WORD.is_match(text) && !FRESH.is_match(text) {
        Intent::Update
    } else if CANNOT.is_match(text) && !LOOKUP.is_match(text) {
        // 问「签到任务有哪些」是在查，不是要操作；「帮我创建一个签到任务」是做不到的操作
        Intent::Cannot(if text.contains("签到") {
            CANNOT_CHECKIN
        } else if text.contains("云端") {
            CANNOT_CLOUD_RUN
        } else {
            CANNOT_CHANGE
        })
    } else if CLOUD.is_match(text) {
        Intent::Cloud
    } else if create {
        Intent::Create
    } else {
        Intent::Schedule
    }
}

/// 这句话是不是要新建任务。明确说了「创建」算；只是提到刷步、步数时，
/// 带着「查、看看」这类词就是在问，不当成创建——否则问一句「刷步任务有哪些」
/// 会被回一句「你希望几点执行」。
pub fn wants_create(text: &str) -> bool {
    FRESH.is_match(text) || (STEP.is_match(text) && !LOOKUP.is_match(text))
}

pub fn is_fresh_create(text: &str) -> bool {
    FRESH.is_match(text) && !is_query(text)
}

/// 像是在提问的话。有待确认的计划时，这类话不当成对计划的修改。
pub fn is_query(text: &str) -> bool {
    QUERY.is_match(text)
}

/// 针对已有任务本身的操作词：删除、暂停、启用、签到、云端执行。带着这些词的话
/// 不该被当成对草稿字段的修改——哪怕里面碰巧有时间或星期（「把每日刷步删掉」的「每日」）。
static TASK_ACTION: LazyLock<Regex> =
    LazyLock::new(|| re(r"删除|删掉|移除|复制|暂停|停用|启用|恢复|签到|云端|在云端跑|切换.*云端"));

/// 用户这句话像是在改草稿的字段吗：至少能解析出时间、星期或账号之一，并且不是
/// 针对已有任务的删除/暂停/签到/云端操作。「改成 10 点」这种句子会被 [`route`] 归到
/// `Cannot(修改)`，但有待确认的草稿时它其实是在改这份草稿。
pub fn patchable(text: &str) -> bool {
    if TASK_ACTION.is_match(text) {
        return false;
    }
    let draft = parse_draft(text);
    draft.unsupported.is_none()
        && (!draft.accounts.is_empty() || !draft.times.is_empty() || draft.days.is_some())
}

/// 话里带着「修改、改成」这类改动说法（还没解析出具体字段也算）。
static CHANGE_WORD: LazyLock<Regex> =
    LazyLock::new(|| re(r"修改|改成|改为|改到|改一下|换到|换成|调到|暂停|停用|启用|恢复"));

/// 有待确认的草稿时，这句话算不算在改草稿：没有删除/暂停/签到/云端这类
/// 「对已有任务的操作」，并且带着改动说法或能解析出字段。
/// 「改一下」这种没解析出字段的也会进 [`patch_turn`]，由它追问要改哪一项。
pub fn tries_patch(text: &str) -> bool {
    !TASK_ACTION.is_match(text) && (CHANGE_WORD.is_match(text) || patchable(text))
}

/// 是不是在要求撤销上一次修改：「撤销这次修改」「撤销上一次修改」「撤回」「改回去」「还原」。
/// 只认明确的撤销说法，单独一个「恢复」留给暂停/恢复任务。
static UNDO: LazyLock<Regex> = LazyLock::new(|| re(r"撤销|撤回|改回去|改回原样|恢复原样|还原"));

pub fn wants_undo(text: &str) -> bool {
    UNDO.is_match(text)
}

// 时：点 / 时 / 冒号。中文数字的「十位」形式要排在个位前面，否则「十二」只认出「十」；
// 「一刻」「三刻」同理，要排在单个数字前面。数字和单位之间允许空白（「9 点」），
// 但单位不能省：没有单位的裸数字是步数、年份或次数，不是时间。
// 「两」「零」也是日常说法：「两点半」「零点」「九点零五分」。
static TIME: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(\d{1,2}|[一二两三四五六七八九]?十[一二两三四五六七八九]?|[零一二两三四五六七八九])\s*(?:[:：]\s*(\d{1,2})|[点时]\s*(半|[一三]刻|\d{1,2}分?|(?:[一二两三四五六七八九]?十[一二两三四五六七八九]?|零[一二两三四五六七八九]?|[一二两三四五六七八九])分?)?)",
    )
});
static PERIOD: LazyLock<Regex> =
    LazyLock::new(|| re(r"下午|晚上|傍晚|中午|午后|夜里|午夜|凌晨|早上|早晨|上午|清晨"));
/// 时点前面多远内的时段词才算修饰它（「早上 9 点和晚上 10 点」各认各的）
const PERIOD_REACH: usize = 8;

/// 一到五十九的中文数字。「零五」这样的分钟写法也认。
fn chinese_number(raw: &str) -> Option<u32> {
    let digit = |c: char| {
        Some(match c {
            '零' => 0,
            '一' => 1,
            '两' | '二' => 2,
            '三' => 3,
            '四' => 4,
            '五' => 5,
            '六' => 6,
            '七' => 7,
            '八' => 8,
            '九' => 9,
            _ => return None,
        })
    };
    match raw.chars().collect::<Vec<_>>().as_slice() {
        ['十'] => Some(10),
        [d] => digit(*d),
        ['零', d] => digit(*d),
        [d, '十'] => digit(*d).map(|tens| tens * 10),
        ['十', d] => digit(*d).map(|units| 10 + units),
        [d, '十', u] => digit(*d)
            .zip(digit(*u))
            .map(|(tens, units)| tens * 10 + units),
        _ => None,
    }
}

/// 时点前面的时段词。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    Am,
    Pm,
    /// 晚上、夜里：和下午一样往后推，但 12 点指零点、1–3 点指凌晨那几点
    Night,
}

fn period_before(prefix: &str) -> Option<Period> {
    let tail: String = prefix
        .chars()
        .rev()
        .take(PERIOD_REACH)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let word = PERIOD.find_iter(&tail).last()?.as_str();
    Some(match word {
        "凌晨" | "早上" | "早晨" | "上午" | "清晨" => Period::Am,
        "晚上" | "夜里" | "午夜" => Period::Night,
        _ => Period::Pm,
    })
}

/// 找出话里所有的时点，换成 24 小时制的 `HH:MM`。没有单位的数字不算时间。
/// `carry` 是上一轮已经说过的时段：这一句只补了「10 点」时，沿用之前说的「晚上」。
pub fn parse_times(text: &str) -> Vec<String> {
    parse_times_with(text, None)
}

/// 同上，`carry` 用于同一份计划里的补充（跨轮记住「晚上」这类时段）。
pub fn parse_times_with(text: &str, carry: Option<Period>) -> Vec<String> {
    let mut times: Vec<String> = Vec::new();
    for caps in TIME.captures_iter(text) {
        let Some(whole) = caps.get(0) else {
            continue;
        };
        // 「晚一点」「早一点」里的「一点」是「a little」，不是一点钟
        if text[..whole.start()]
            .chars()
            .next_back()
            .is_some_and(|c| matches!(c, '晚' | '早' | '快' | '慢' | '多' | '少'))
        {
            continue;
        }
        let hour = match caps[1].parse::<u32>() {
            Ok(hour) => Some(hour),
            Err(_) => chinese_number(&caps[1]),
        };
        let Some(mut hour) = hour else { continue };
        let minute = if let Some(raw) = caps.get(2) {
            raw.as_str().parse::<u32>().ok()
        } else {
            match caps.get(3).map(|m| m.as_str()) {
                Some("半") => Some(30),
                Some("一刻") => Some(15),
                Some("三刻") => Some(45),
                Some(raw) if raw.ends_with('分') => {
                    chinese_number(&raw[..raw.len() - '分'.len_utf8()])
                }
                Some(raw) if raw.chars().all(|c| c.is_ascii_digit()) => raw.parse().ok(),
                Some(raw) => chinese_number(raw),
                None => Some(0),
            }
        };
        let Some(minute) = minute else {
            continue;
        };
        let period = period_before(&text[..whole.start()]).or(carry);
        // 下午、晚上都往后推 12 小时；晚上 1–3 点是凌晨那几点，晚上 12 点是零点
        match period {
            Some(Period::Pm) if hour < 12 => hour += 12,
            Some(Period::Night) if (4..12).contains(&hour) => hour += 12,
            _ => {}
        }
        if hour == 12 && matches!(period, Some(Period::Night) | Some(Period::Am)) {
            hour = 0;
        }
        // 零点写作 24 点的习惯说法
        if hour == 24 && minute == 0 {
            hour = 0;
        }
        if hour > 23 || minute > 59 {
            continue;
        }
        let time = format!("{hour:02}:{minute:02}");
        if !times.contains(&time) {
            times.push(time);
        }
        if times.len() == 4 {
            break;
        }
    }
    times
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Days {
    /// 0 = 周日 … 6 = 周六，升序去重
    pub days: Vec<u32>,
    /// 用户有没有明确说星期；没说时是默认的每天
    pub explicit: bool,
}

static EVERY_DAY: LazyLock<Regex> = LazyLock::new(|| re(r"每天|每日|天天|一周七天"));
static WEEKDAYS: LazyLock<Regex> =
    LazyLock::new(|| re(r"工作日|周一到周五|星期一到星期五|礼拜一到礼拜五"));
static WEEKEND: LazyLock<Regex> = LazyLock::new(|| re(r"周末|星期六日|周六日|礼拜六日"));
/// 区间说法：「周一到周六」是一到六，不是「一」和「六」两天
static DAY_RANGE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?:周|星期|礼拜)([一二三四五六日天])\s*(?:到|至|~|-|—)\s*(?:周|星期|礼拜)?([一二三四五六日天])",
    )
});
static DAY_RUN: LazyLock<Regex> = LazyLock::new(|| re(r"(?:周|星期|礼拜)([一二三四五六日天]+)"));

/// 星期几的汉字换成 0–6（0 是周日）。
fn day_of(c: char) -> Option<u32> {
    Some(match c {
        '一' => 1,
        '二' => 2,
        '三' => 3,
        '四' => 4,
        '五' => 5,
        '六' => 6,
        '日' | '天' => 0,
        _ => return None,
    })
}

/// 话里的星期。没提到时返回「每天」，但标明是默认值。
pub fn parse_days(text: &str) -> Days {
    let all = || vec![0, 1, 2, 3, 4, 5, 6];
    let mut days: Vec<u32> = Vec::new();
    let push = |day: u32, days: &mut Vec<u32>| {
        if !days.contains(&day) {
            days.push(day);
        }
    };
    if [
        "周末不跑",
        "周末不执行",
        "周末不运行",
        "跳过周末",
        "周末休息",
    ]
    .iter()
    .any(|word| text.contains(word))
    {
        return Days {
            days: (1..=5).collect(),
            explicit: true,
        };
    }
    if EVERY_DAY.is_match(text) {
        return Days {
            days: all(),
            explicit: true,
        };
    }
    if WEEKDAYS.is_match(text) {
        (1..=5).for_each(|day| push(day, &mut days));
    }
    if WEEKEND.is_match(text) {
        [0, 6].into_iter().for_each(|day| push(day, &mut days));
    }
    // 先展开区间，再认零散的星期；重复的由 push 去掉
    for caps in DAY_RANGE.captures_iter(text) {
        let (Some(from), Some(to)) = (
            caps[1].chars().next().and_then(day_of),
            caps[2].chars().next().and_then(day_of),
        ) else {
            continue;
        };
        let mut day = from;
        // 从周一到周日要绕过一圈，最多 7 天
        for _ in 0..7 {
            push(day, &mut days);
            if day == to {
                break;
            }
            day = (day + 1) % 7;
        }
    }
    for caps in DAY_RUN.captures_iter(text) {
        for day in caps[1].chars().filter_map(day_of) {
            push(day, &mut days);
        }
    }
    if days.is_empty() {
        return Days {
            days: all(),
            explicit: false,
        };
    }
    days.sort_unstable();
    Days {
        days,
        explicit: true,
    }
}

/// 话里点到的账号。别名（账号2）最具体，其次是「备用」「主账号」这类习惯说法。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Primary,
    Secondary,
    Number(u32),
}

static NUMBERED: LazyLock<Regex> = LazyLock::new(|| re(r"账号\s*(\d+)"));
static SECONDARY: LazyLock<Regex> = LazyLock::new(|| re(r"备用|第二个|2\s*号|账号\s*[二2]"));
static PRIMARY: LazyLock<Regex> =
    LazyLock::new(|| re(r"主账号|主号|第一个|首个|1\s*号|账号\s*[一1]"));

pub fn parse_account(text: &str) -> Option<Pick> {
    parse_accounts(text).into_iter().next()
}

/// 话里点到的所有账号，按出现的先后排序、去重。「主账号和备用账号」是两个。
pub fn parse_accounts(text: &str) -> Vec<Pick> {
    let mut hits: Vec<(usize, Pick)> = Vec::new();
    // 「账号2」里的「2」也是「第二个」的说法：编号已经指明了是哪个账号，不再重复算
    let mut numbered: Vec<(usize, usize)> = Vec::new();
    for caps in NUMBERED.captures_iter(text) {
        if let (Some(whole), Ok(n)) = (caps.get(0), caps[1].parse::<u32>()) {
            hits.push((whole.start(), Pick::Number(n)));
            numbered.push((whole.start(), whole.end()));
        }
    }
    let inside = |at: usize, spans: &[(usize, usize)]| {
        spans.iter().any(|&(start, end)| (start..end).contains(&at))
    };
    for found in PRIMARY.find_iter(text) {
        if !inside(found.start(), &numbered) {
            hits.push((found.start(), Pick::Primary));
        }
    }
    for found in SECONDARY.find_iter(text) {
        if !inside(found.start(), &numbered) {
            hits.push((found.start(), Pick::Secondary));
        }
    }
    hits.sort_by_key(|(at, _)| *at);
    let mut picks: Vec<Pick> = Vec::new();
    for (_, pick) in hits {
        if !picks.contains(&pick) {
            picks.push(pick);
        }
    }
    picks
}

/// 把说法换成账号别名。「主账号」是第一个启用的账号，「备用」是第二个。
/// 数字别名（账号9）原样带出去，由计划校验报告「不存在」。
pub fn account_reference(pick: Pick, accounts: &[AccountView]) -> Option<String> {
    match pick {
        Pick::Number(n) => Some(format!("账号{n}")),
        Pick::Primary | Pick::Secondary => {
            let index = usize::from(pick == Pick::Secondary);
            accounts
                .iter()
                .filter(|a| a.enabled)
                .nth(index)
                .map(|a| a.reference.clone())
        }
    }
}

/// 一组说法换成一串别名，保持顺序、不重复。
pub fn account_references(picks: &[Pick], accounts: &[AccountView]) -> Vec<String> {
    let mut refs: Vec<String> = Vec::new();
    for pick in picks {
        if let Some(reference) = account_reference(*pick, accounts)
            && !refs.contains(&reference)
        {
            refs.push(reference);
        }
    }
    refs
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    pub accounts: Vec<Pick>,
    pub times: Vec<String>,
    /// `None` 表示用户没说星期，用默认的每天
    pub days: Option<Days>,
    /// 时间表还表达不了的原因
    pub unsupported: Option<String>,
}

impl Draft {
    pub fn account(&self) -> Option<Pick> {
        self.accounts.first().copied()
    }
}

/// 从一句话里抽出创建刷步任务要用的字段。
pub fn parse_draft(text: &str) -> Draft {
    // 「今天」多半是起点（「今天开始每天九点」），单独的「今天跑一次」才是一次性要求
    let today_once = text.contains("今天")
        && !EVERY_DAY.is_match(text)
        && !text.contains("开始")
        && !text.contains("每天");
    if UNSUPPORTED.is_match(text) || today_once {
        return Draft {
            unsupported: Some(
                "当前任务计划只支持按星期重复的时间表，一次性的时间、法定节假日和步数目标还不能通过对话创建"
                    .into(),
            ),
            ..Draft::default()
        };
    }
    let days = parse_days(text);
    Draft {
        accounts: parse_accounts(text),
        times: parse_times(text),
        days: days.explicit.then_some(days),
        unsupported: None,
    }
}

/// 计划里原来的钟点是下午或晚上时，补充只说了「10 点」也该按晚上算。
pub fn carry_period(hour: u32) -> Option<Period> {
    (hour >= 12).then_some(Period::Pm)
}

/// 缺字段时只问最关键的一项。
pub fn ask_for(missing: &[String], issues: &[String]) -> String {
    if let Some(issue) = issues.first() {
        return format!("{issue}。换一个再试试？");
    }
    match missing.first().map(String::as_str) {
        Some("执行时间") => "你希望几点执行？可以像「早上 8:30」这样说。".into(),
        Some("账号") => {
            "要绑定哪个 Zepp Life 账号？可以说「主账号」「备用账号」或「账号2」。".into()
        }
        Some("重复的星期") => "每周哪几天执行？可以说「每天」「工作日」或「周末」。".into(),
        _ => "还有一项需要你补充，请再说得具体一点。".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_in_common_wording_are_parsed() {
        assert_eq!(parse_times("十点"), ["10:00"]);
        assert_eq!(parse_times("上午十点"), ["10:00"]);
        assert_eq!(parse_times("把刷步改成上午十点"), ["10:00"]);
        assert_eq!(parse_times("工作日早上 9 点给主账号刷步"), ["09:00"]);
        assert_eq!(parse_times("每天晚上 10 点给备用账号刷步"), ["22:00"]);
        assert_eq!(parse_times("每天 8:30 刷步"), ["08:30"]);
        assert_eq!(parse_times("九点半"), ["09:30"]);
        assert_eq!(parse_times("下午三点二十分"), ["15:20"]);
        assert_eq!(parse_times("晚上十二点"), ["00:00"]);
        assert_eq!(parse_times("凌晨 12 点"), ["00:00"]);
        // 「两」「零」也是平时的说法
        assert_eq!(parse_times("两点半"), ["02:30"]);
        assert_eq!(parse_times("零点"), ["00:00"]);
        assert_eq!(parse_times("九点零五分"), ["09:05"]);
        // 晚上 1–3 点是凌晨那几点，不是下午
        assert_eq!(parse_times("晚上三点"), ["03:00"]);
        // 两个时点各认各的时段
        assert_eq!(parse_times("早上 9 点和晚上 10 点"), ["09:00", "22:00"]);
        assert_eq!(parse_times("九点一刻 和 九点三刻"), ["09:15", "09:45"]);
        // 补充时说的时间沿用上一轮的时段
        assert_eq!(
            parse_times_with("改成 10 点", Some(Period::Pm)),
            ["22:00"],
            "上一轮说的是晚上，这一句只补了钟点"
        );
        assert_eq!(
            parse_times_with("改成早上 10 点", Some(Period::Pm)),
            ["10:00"],
            "这一句自己说了时段，就不沿用"
        );
    }

    /// 步数、年份、次数里的数字不是时间：没有单位的数字一律不当时间。
    #[test]
    fn bare_numbers_are_not_times() {
        assert!(parse_times("每天刷 18000 步").is_empty());
        assert!(parse_times("目标 1.8 万到 2.2 万").is_empty());
        assert!(parse_times("一天三次").is_empty());
        assert!(parse_times("2026 年的计划").is_empty());
        assert!(parse_times("二十五点").is_empty());
        // 「晚一点」是 a little，不是一点钟
        assert!(parse_times("每天晚一点刷步").is_empty());
        assert!(parse_times("早一点提醒我").is_empty());
    }

    #[test]
    fn weekdays_default_to_every_day_unless_stated() {
        let unstated = parse_days("早上 9 点刷步");
        assert_eq!(unstated.days, [0, 1, 2, 3, 4, 5, 6]);
        assert!(!unstated.explicit, "没说星期时是默认值，不是用户说的");
        assert_eq!(parse_days("工作日").days, [1, 2, 3, 4, 5]);
        assert_eq!(parse_days("周一到周五").days, [1, 2, 3, 4, 5]);
        assert_eq!(parse_days("周末").days, [0, 6]);
        assert_eq!(parse_days("改成晚上八点，周末不跑").days, [1, 2, 3, 4, 5]);
        assert_eq!(parse_days("每周一三五").days, [1, 3, 5]);
        assert_eq!(parse_days("星期天").days, [0]);
        assert_eq!(parse_days("工作日和周末").days, [0, 1, 2, 3, 4, 5, 6]);
        // 区间是一个范围，不是两端那两天
        assert_eq!(parse_days("周一到周六").days, [1, 2, 3, 4, 5, 6]);
        assert_eq!(parse_days("周二到周五").days, [2, 3, 4, 5]);
        assert_eq!(parse_days("周五到周一").days, [0, 1, 5, 6], "跨过周日");
    }

    fn accounts() -> Vec<AccountView> {
        (1..=3)
            .map(|n| AccountView {
                reference: format!("账号{n}"),
                label: format!("138****000{n}"),
                enabled: n != 1,
                has_password: true,
            })
            .collect()
    }

    #[test]
    fn account_wording_maps_to_aliases() {
        let accounts = accounts();
        // 第一个账号停用了：「主账号」落到下一个启用的账号
        assert_eq!(
            account_reference(Pick::Primary, &accounts).as_deref(),
            Some("账号2")
        );
        assert_eq!(
            account_reference(Pick::Secondary, &accounts).as_deref(),
            Some("账号3")
        );
        assert_eq!(
            account_reference(Pick::Number(1), &accounts).as_deref(),
            Some("账号1")
        );
        // 不存在的编号原样带出去，由计划校验说出「不存在」
        assert_eq!(
            account_reference(Pick::Number(9), &accounts).as_deref(),
            Some("账号9")
        );
        assert_eq!(parse_account("给备用账号刷步"), Some(Pick::Secondary));
        assert_eq!(parse_account("用账号3"), Some(Pick::Number(3)));
        // 说了两个账号就带两个
        assert_eq!(
            parse_accounts("主账号和备用账号都刷步"),
            [Pick::Primary, Pick::Secondary]
        );
        assert_eq!(
            account_references(&parse_accounts("账号2 和 账号1"), &accounts),
            ["账号2", "账号1"],
            "按说的顺序"
        );
    }

    /// 与设计稿 `interaction.test.mjs` 里的用例一一对应。
    #[test]
    fn draft_parsing_matches_the_prototype_cases() {
        assert!(
            parse_draft("工作日早上 9 点给主账号刷步")
                .unsupported
                .is_none()
        );
        let unsupported = parse_draft("明天早上 9 点刷步");
        assert!(
            unsupported.unsupported.is_some(),
            "一次性时间不能进可执行任务"
        );
        assert!(parse_draft("法定工作日刷步").unsupported.is_some());
        assert!(parse_draft("目标 1.8 万到 2.2 万").unsupported.is_some());
        assert!(parse_draft("下周一早上 9 点刷步").unsupported.is_some());
        assert!(
            parse_draft("今天开始每天九点刷步").unsupported.is_none(),
            "「今天开始」是起点，不是一次性要求"
        );
        assert!(parse_draft("今天跑一次").unsupported.is_some());

        let partial = parse_draft("刷步");
        assert!(partial.times.is_empty());
        assert!(partial.days.is_none());
        assert_eq!(parse_account("刷步"), None);
    }

    #[test]
    fn routing_puts_execute_before_create() {
        assert_eq!(route("立即执行主账号刷步任务"), Intent::Execute);
        assert_eq!(route("创建一个刷步任务"), Intent::Create);
        assert_eq!(route("昨天失败的任务有哪些"), Intent::Runs);
        assert_eq!(route("云端同步状态"), Intent::Cloud);
        assert_eq!(route("看看今天的执行安排"), Intent::Schedule);
        // 问刷步任务不是要新建
        assert_eq!(route("查一下刷步任务"), Intent::Schedule);
        assert_eq!(route("刷步任务有哪些"), Intent::Schedule);
        assert_eq!(route("刷步"), Intent::Create, "只说了刷步，按新建处理");
        // 「执行」后面跟的是「的任务」：这是在建任务，不是要执行
        assert_eq!(route("创建一个每天 9 点执行的任务"), Intent::Create);
        assert_eq!(route("执行主号的任务"), Intent::Execute);
        assert_eq!(route("帮我执行刷步任务"), Intent::Execute);
        assert_eq!(
            route("有没有执行任务失败的情况"),
            Intent::Runs,
            "问失败情况的算看记录"
        );
        // 「帮我创建一个每天跑的刷步任务」是建任务，不是执行
        assert_eq!(route("帮我创建一个每天跑的刷步任务"), Intent::Create);
        assert_eq!(route("现在给我建个任务"), Intent::Create);
        // 时间表里还没有的操作，直接说做不到，不硬套成新建刷步
        assert_eq!(
            route("帮我创建一个签到任务"),
            Intent::Cannot(CANNOT_CHECKIN)
        );
        assert_eq!(route("把每日刷步删掉"), Intent::Delete);
        assert_eq!(route("暂停晚间刷步"), Intent::Update);
        assert_eq!(route("让它在云端执行"), Intent::Cannot(CANNOT_CLOUD_RUN));
        // 问签到安排仍是查询
        assert_eq!(route("今天签到跑了吗"), Intent::Runs);
        assert!(is_fresh_create("创建一个刷步任务"));
        assert!(!is_fresh_create("改成备用账号"));
    }

    #[test]
    fn asks_for_exactly_one_missing_field() {
        assert!(ask_for(&["账号".into(), "执行时间".into()], &[]).contains("账号"));
        assert!(ask_for(&["执行时间".into()], &[]).contains("几点"));
        assert!(ask_for(&["重复的星期".into()], &[]).contains("哪几天"));
        // 有校验问题时先说问题
        assert!(ask_for(&[], &["账号 138****0000 已停用".into()]).contains("已停用"));
    }
}
