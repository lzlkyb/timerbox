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
    /// 立即执行：管家不做这件事，交给任务卡
    Execute,
    /// 其它一律当作查安排
    Schedule,
}

/// 明确要执行：带了「立即、帮我」这类词，或「执行一下」
static EXECUTE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?:立即|马上|帮我|现在|直接|赶紧).{0,6}(?:执行|运行|跑)|(?:执行|运行|跑)(?:一下|一次|全部|所有)",
    )
});
/// 「执行主号的任务」这种没带「立即」的说法。后面必须紧跟对象：
/// 「创建一个每天 9 点执行的任务」里的「执行」后面跟的是「的」，不算
static EXECUTE_LOOSE: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?:执行|运行|跑)(?:一下|一次|全部|所有|主号|主账号|备用|刷步|任务)"));
static RUNS: LazyLock<Regex> =
    LazyLock::new(|| re(r"失败|错误|日志|记录|异常|授权|没跑|没执行|没签"));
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
/// 时间表还表达不了的要求：一次性、法定节假日、步数目标
static UNSUPPORTED: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"明天|后天|今天|一次|单次|只跑|节假日|法定|调休|节日|目标\s*\d|\d+(?:\.\d+)?\s*万|\d{4,}\s*步",
    )
});

pub fn route(text: &str) -> Intent {
    let runs = RUNS.is_match(text);
    // 「立即执行刷步任务」同时带了「刷步」：先认执行，再认记录、云端、创建
    if EXECUTE.is_match(text) || (!runs && EXECUTE_LOOSE.is_match(text)) {
        Intent::Execute
    } else if runs {
        Intent::Runs
    } else if CLOUD.is_match(text) {
        Intent::Cloud
    } else if wants_create(text) {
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

// 时：点 / 时 / 冒号。中文数字的「十位」形式要排在个位前面，否则「十二」只认出「十」；
// 「一刻」「三刻」同理，要排在单个数字前面。数字和单位之间允许空白（「9 点」），
// 但单位不能省：没有单位的裸数字是步数、年份或次数，不是时间。
static TIME: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(\d{1,2}|[一二三四五六七八九]?十[一二三四五六七八九]?|[一二三四五六七八九])\s*(?:[:：]\s*(\d{1,2})|[点时]\s*(半|[一三]刻|\d{1,2}分?|[一二三四五六七八九]?十[一二三四五六七八九]?分?|[一二三四五六七八九]分?)?)",
    )
});
static PERIOD: LazyLock<Regex> =
    LazyLock::new(|| re(r"下午|晚上|傍晚|中午|午后|夜里|午夜|凌晨|早上|早晨|上午|清晨"));
/// 时点前面多远内的时段词才算修饰它（「早上 9 点和晚上 10 点」各认各的）
const PERIOD_REACH: usize = 8;

/// 一到五十九的中文数字。
fn chinese_number(raw: &str) -> Option<u32> {
    let digit = |c: char| {
        Some(match c {
            '一' => 1,
            '二' => 2,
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
        [d] => digit(*d),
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
enum Period {
    Am,
    Pm,
    /// 晚上、夜里：和下午一样往后推，但 12 点指零点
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
pub fn parse_times(text: &str) -> Vec<String> {
    let mut times: Vec<String> = Vec::new();
    for caps in TIME.captures_iter(text) {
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
        let Some(whole) = caps.get(0) else {
            continue;
        };
        let period = period_before(&text[..whole.start()]);
        // 下午、晚上都往后推 12 小时；「晚上 12 点」「凌晨 12 点」说的是零点
        if matches!(period, Some(Period::Pm | Period::Night)) && hour < 12 {
            hour += 12;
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
static DAY_RUN: LazyLock<Regex> = LazyLock::new(|| re(r"(?:周|星期|礼拜)([一二三四五六日天]+)"));

/// 话里的星期。没提到时返回「每天」，但标明是默认值。
pub fn parse_days(text: &str) -> Days {
    let all = || vec![0, 1, 2, 3, 4, 5, 6];
    let mut days: Vec<u32> = Vec::new();
    let push = |day: u32, days: &mut Vec<u32>| {
        if !days.contains(&day) {
            days.push(day);
        }
    };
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
    for caps in DAY_RUN.captures_iter(text) {
        for c in caps[1].chars() {
            let day = match c {
                '一' => 1,
                '二' => 2,
                '三' => 3,
                '四' => 4,
                '五' => 5,
                '六' => 6,
                _ => 0,
            };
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
    if let Some(caps) = NUMBERED.captures(text) {
        return caps[1].parse::<u32>().ok().map(Pick::Number);
    }
    if SECONDARY.is_match(text) {
        return Some(Pick::Secondary);
    }
    PRIMARY.is_match(text).then_some(Pick::Primary)
}

/// 把说法换成账号别名。「主账号」是第一个启用的账号，「备用」是第二个。
pub fn account_reference(pick: Pick, accounts: &[AccountView]) -> Option<String> {
    match pick {
        Pick::Number(n) => accounts
            .iter()
            .find(|a| a.reference == format!("账号{n}"))
            .map(|a| a.reference.clone()),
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

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Draft {
    pub account: Option<Pick>,
    pub times: Vec<String>,
    /// `None` 表示用户没说星期，用默认的每天
    pub days: Option<Days>,
    /// 时间表还表达不了的原因
    pub unsupported: Option<String>,
}

/// 从一句话里抽出创建刷步任务要用的字段。
pub fn parse_draft(text: &str) -> Draft {
    if UNSUPPORTED.is_match(text) {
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
        account: parse_account(text),
        times: parse_times(text),
        days: days.explicit.then_some(days),
        unsupported: None,
    }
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
        assert_eq!(parse_times("工作日早上 9 点给主账号刷步"), ["09:00"]);
        assert_eq!(parse_times("每天晚上 10 点给备用账号刷步"), ["22:00"]);
        assert_eq!(parse_times("每天 8:30 刷步"), ["08:30"]);
        assert_eq!(parse_times("九点半"), ["09:30"]);
        assert_eq!(parse_times("下午三点二十分"), ["15:20"]);
        assert_eq!(parse_times("晚上十二点"), ["00:00"]);
        assert_eq!(parse_times("凌晨 12 点"), ["00:00"]);
        // 两个时点各认各的时段
        assert_eq!(parse_times("早上 9 点和晚上 10 点"), ["09:00", "22:00"]);
        assert_eq!(parse_times("九点一刻 和 九点三刻"), ["09:15", "09:45"]);
    }

    /// 步数、年份、次数里的数字不是时间：没有单位的数字一律不当时间。
    #[test]
    fn bare_numbers_are_not_times() {
        assert!(parse_times("每天刷 18000 步").is_empty());
        assert!(parse_times("目标 1.8 万到 2.2 万").is_empty());
        assert!(parse_times("一天三次").is_empty());
        assert!(parse_times("2026 年的计划").is_empty());
        assert!(parse_times("二十五点").is_empty());
    }

    #[test]
    fn weekdays_default_to_every_day_unless_stated() {
        let unstated = parse_days("早上 9 点刷步");
        assert_eq!(unstated.days, [0, 1, 2, 3, 4, 5, 6]);
        assert!(!unstated.explicit, "没说星期时是默认值，不是用户说的");
        assert_eq!(parse_days("工作日").days, [1, 2, 3, 4, 5]);
        assert_eq!(parse_days("周一到周五").days, [1, 2, 3, 4, 5]);
        assert_eq!(parse_days("周末").days, [0, 6]);
        assert_eq!(parse_days("每周一三五").days, [1, 3, 5]);
        assert_eq!(parse_days("星期天").days, [0]);
        assert_eq!(parse_days("工作日和周末").days, [0, 1, 2, 3, 4, 5, 6]);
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
        assert_eq!(account_reference(Pick::Number(9), &accounts), None);
        assert_eq!(parse_account("给备用账号刷步"), Some(Pick::Secondary));
        assert_eq!(parse_account("用账号3"), Some(Pick::Number(3)));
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
        assert_eq!(
            route("有没有执行任务失败的情况"),
            Intent::Runs,
            "问失败情况的算看记录"
        );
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
