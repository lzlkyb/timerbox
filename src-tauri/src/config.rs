//! 应用配置：账号列表、任务列表（每个任务自带时间表与参数）、全局间隔与自启。
//! 落盘为加密 JSON（config.dat）；密码不明文。
//!
//! 从 v1（只有刷步、时间表在顶层）升级到 v2（多任务）时，旧字段不会直接丢弃：
//! `load()` 里通过 [`migrate_legacy`] 把顶层 `run_times/weekdays/jitter_mins/...`
//! 合成为一条 `zepp-step` 任务。是否迁移由 `schema` 版本号判定，
//! 不能靠「tasks 是否为空」——用户可能主动删光任务，那样会被误判成旧配置而复活一条。

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::store;

/// 当前配置格式版本。v1 没有这个字段（缺省 0）。
pub const SCHEMA_VERSION: u32 = 2;
/// 单个执行写入的步数上限：超过这个值没有现实意义，也容易触发云端异常。
pub const MAX_STEP_LIMIT: u32 = 100_000;
/// 账号间隔上限（秒）：避免误填把一次执行拖成几小时。
pub const MAX_GAP_SECS: u64 = 3_600;
/// 时间抖动上限（分钟）：再大就会和下一个执行点重叠，失去"准点"意义。
pub const MAX_JITTER_MINS: u32 = 30;

/// 窗口尺寸下限，必须与 `tauri.conf.json` 的 `minWidth/minHeight` 一致。
/// 两处不同步的后果：记住的尺寸小于允许的最小值时，窗口被系统钳住，
/// 而配置里仍存着那个小值，用户每次打开都要重新拉一次。
pub const MIN_WIN_W: u32 = 720;
pub const MIN_WIN_H: u32 = 560;
/// 上限只用于拦脏数据（显示器拔掉后可能留下 8000 宽的残值）。
pub const MAX_WIN_W: u32 = 10_000;
pub const MAX_WIN_H: u32 = 10_000;

/// 刷步任务的固定 id：旧版配置迁移后用它，marker 的旧格式也归到它名下。
pub const ZEPP_STEP_ID: &str = "zepp-step";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub user: String,
    pub password: String,
    /// 是否启用该账号
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// 单个任务的时间表。从 v1 的全局配置下放到任务级：
/// 刷步一天三次、签到一天两次，混在一张表里根本无法表达。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Schedule {
    /// 本地时间执行点，如 ["08:30","12:39","22:49"]
    #[serde(default = "default_times")]
    pub times: Vec<String>,
    /// 允许自动执行的星期（0=周日 … 6=周六）
    #[serde(default = "default_weekdays")]
    pub weekdays: Vec<u32>,
    /// 定时触发的随机延迟上限（分钟）。只往后抖，不会提前触发，0 = 准点。
    #[serde(default = "default_jitter")]
    pub jitter_mins: u32,
}

impl Default for Schedule {
    fn default() -> Self {
        Self {
            times: default_times(),
            weekdays: default_weekdays(),
            jitter_mins: default_jitter(),
        }
    }
}

/// 任务类型 + 该类型专属的参数。
/// 新增任务类型只需在这里加一个变体，并在执行层（`commands::dispatch`）加一条分支；
/// 调度、日志、UI 骨架都不用改。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum TaskSpec {
    /// 刷步：往 Zepp Life 写当日步数
    ZeppStep {
        #[serde(default = "default_min")]
        min_step: u32,
        #[serde(default = "default_max")]
        max_step: u32,
        /// 是否写入云端后回读校验
        #[serde(default = "default_true")]
        verify: bool,
    },
}

impl TaskSpec {
    /// 面向用户的类型名，用于日志/任务列表展示。
    pub fn label(&self) -> &'static str {
        match self {
            Self::ZeppStep { .. } => "刷步",
        }
    }

    pub fn kind_id(&self) -> &'static str {
        match self {
            Self::ZeppStep { .. } => ZEPP_STEP_ID,
        }
    }

    /// 步数区间（仅刷步任务有意义）。
    pub fn step_range(&self) -> Option<(u32, u32, bool)> {
        match self {
            Self::ZeppStep {
                min_step,
                max_step,
                verify,
            } => Some((*min_step, *max_step, *verify)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskConfig {
    /// 稳定标识：marker、日志、重试状态都按它索引，改了等于换了一个任务
    pub id: String,
    /// 展示名，可改
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub schedule: Schedule,
    #[serde(flatten)]
    pub spec: TaskSpec,
}

impl TaskConfig {
    /// 默认的刷步任务：与 v1 的默认值一致，避免升级后行为突变。
    pub fn default_zepp_step() -> Self {
        Self {
            id: ZEPP_STEP_ID.into(),
            name: "刷步".into(),
            enabled: true,
            schedule: Schedule::default(),
            spec: TaskSpec::ZeppStep {
                min_step: default_min(),
                max_step: default_max(),
                verify: true,
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    /// 配置格式版本；写入时总是当前版本
    #[serde(default)]
    pub schema: u32,
    #[serde(default)]
    pub accounts: Vec<Account>,
    /// 任务列表。空列表是合法状态（用户主动删光 = 什么都不做）
    #[serde(default)]
    pub tasks: Vec<TaskConfig>,
    /// 多账号之间的登录间隔秒数，降低 429 概率（全局，因为账号是共享的）
    #[serde(default = "default_gap")]
    pub sleep_gap_secs: u64,
    /// 开机自启。由软件维护（每次启动按此值写/清注册表），
    /// 不直接读注册表是因为 exe 路径会随 debug→release 变化，需要能自愈。
    #[serde(default = "default_true")]
    pub autostart: bool,
    /// 窗口几何记忆。
    ///
    /// 纯附加字段：旧配置没有它时 `#[serde(default)]` 给出默认值，所以**不需要**
    /// 升 `SCHEMA_VERSION` —— 而升版本会让 `migrate_legacy` 对已迁移的配置重新
    /// 走一遍 legacy 合成逻辑，凭空复活一条已删除的任务。
    #[serde(default)]
    pub window: WindowPrefs,
}

/// 窗口尺寸与位置。
///
/// 不放进独立的窗口状态文件，是为了复用配置现有的加密 + 原子写 + 损坏留档：
/// 单独维护一份 JSON 就得多写一遍这三件事，而且窗口状态与配置不同步时
/// 更难判断哪份是新的。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowPrefs {
    pub width: u32,
    pub height: u32,
    /// 屏幕绝对坐标；`None` 表示交给系统居中（首次启动）
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub maximized: bool,
}

impl Default for WindowPrefs {
    fn default() -> Self {
        Self {
            width: 980,
            height: 760,
            x: None,
            y: None,
            maximized: false,
        }
    }
}

fn default_true() -> bool {
    true
}
fn default_min() -> u32 {
    18000
}
fn default_max() -> u32 {
    25000
}
fn default_times() -> Vec<String> {
    vec!["08:30".into(), "12:39".into(), "22:49".into()]
}
fn default_gap() -> u64 {
    15
}
fn default_jitter() -> u32 {
    10
}
fn default_weekdays() -> Vec<u32> {
    vec![0, 1, 2, 3, 4, 5, 6]
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema: SCHEMA_VERSION,
            accounts: Vec::new(),
            tasks: vec![TaskConfig::default_zepp_step()],
            sleep_gap_secs: default_gap(),
            autostart: true,
            window: WindowPrefs::default(),
        }
    }
}

pub fn data_file(data_dir: &Path) -> PathBuf {
    data_dir.join("config.dat")
}

/// 保存配置（加密 + 原子写入，避免写到一半断电丢全部账号）。
pub fn save(data_dir: &Path, config: &AppConfig) -> Result<()> {
    let plain = serde_json::to_vec(config).context("序列化配置失败")?;
    let enc = store::encrypt(&plain)?;
    crate::atomic::write(&data_file(data_dir), enc.as_bytes()).context("写入配置文件失败")
}

/// 读配置；文件不存在返回默认配置（不覆盖原文件）。
/// 解密或解析失败时把原文件留档为 `config.corrupt-<时间戳>` 再返回默认值，
/// 避免下一次保存把损坏前的数据彻底覆盖掉。
pub fn load(data_dir: &Path) -> AppConfig {
    let path = data_file(data_dir);
    let raw = match fs::read(&path) {
        Ok(v) => v,
        Err(_) => return AppConfig::default(),
    };
    let text = String::from_utf8_lossy(&raw);
    let parsed = store::decrypt(&text).ok().and_then(|plain| {
        let mut val: serde_json::Value = serde_json::from_slice(&plain).ok()?;
        migrate_legacy(&mut val);
        serde_json::from_value::<AppConfig>(val).ok()
    });
    match parsed {
        Some(cfg) => cfg,
        None => {
            quarantine(&path, "config");
            AppConfig::default()
        }
    }
}

/// 把 v1 的顶层时间表迁移成一条 `zepp-step` 任务。
///
/// 只在 `schema < 2`（即升级前的旧文件）时执行。识别方式必须是版本号而不是
/// 「tasks 是否为空」：用户清空所有任务后保存，`tasks: []` 是真实意图，
/// 若按空列表判定迁移，下次启动会凭空复活一个任务。
fn migrate_legacy(val: &mut serde_json::Value) {
    let Some(obj) = val.as_object_mut() else {
        return;
    };
    let schema = obj.get("schema").and_then(|v| v.as_u64()).unwrap_or(0);
    if schema >= u64::from(SCHEMA_VERSION) {
        return;
    }

    // v1 的字段名。读完后从 JSON 里摘掉，避免新旧两份并存产生歧义。
    let times = take_str_list(obj, "run_times").unwrap_or_else(default_times);
    let weekdays = take_u32_list(obj, "weekdays").unwrap_or_else(default_weekdays);
    let jitter = take_u32(obj, "jitter_mins").unwrap_or_else(default_jitter);
    let min_step = take_u32(obj, "min_step").unwrap_or_else(default_min);
    let max_step = take_u32(obj, "max_step").unwrap_or_else(default_max);
    let verify = obj
        .remove("verify")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);

    let task = TaskConfig {
        id: ZEPP_STEP_ID.into(),
        name: "刷步".into(),
        enabled: true,
        schedule: Schedule {
            times,
            weekdays,
            jitter_mins: jitter,
        },
        spec: TaskSpec::ZeppStep {
            min_step,
            max_step,
            verify,
        },
    };
    let tasks = obj
        .entry("tasks")
        .or_insert_with(|| serde_json::Value::Array(Vec::new()));
    if let Some(arr) = tasks.as_array_mut() {
        // 旧文件不该有 tasks；万一有（手工改过），保留原有内容并把迁移结果补在后面
        let exists = arr
            .iter()
            .any(|t| t.get("id").and_then(|v| v.as_str()) == Some(ZEPP_STEP_ID));
        if !exists && let Ok(v) = serde_json::to_value(&task) {
            arr.push(v);
        }
    }
    obj.insert("schema".into(), serde_json::json!(SCHEMA_VERSION));
}

fn take_str_list(
    obj: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Option<Vec<String>> {
    let arr = obj.remove(key)?;
    let arr = arr.as_array()?;
    let out: Vec<String> = arr
        .iter()
        .filter_map(|v| v.as_str().map(|s| s.to_string()))
        .collect();
    Some(out)
}

fn take_u32_list(
    obj: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Option<Vec<u32>> {
    let arr = obj.remove(key)?;
    let arr = arr.as_array()?;
    let out: Vec<u32> = arr
        .iter()
        .filter_map(|v| v.as_u64().map(|n| n as u32))
        .collect();
    Some(out)
}

fn take_u32(obj: &mut serde_json::Map<String, serde_json::Value>, key: &str) -> Option<u32> {
    let v = obj.remove(key)?;
    v.as_u64().map(|n| n as u32)
}

/// 把无法解析的文件改名留档（保留原始密文，便于人工恢复）。
fn quarantine(path: &std::path::Path, prefix: &str) {
    if !path.exists() {
        return;
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let bak = path.with_file_name(format!("{}.corrupt-{}", prefix, ts));
    let _ = fs::rename(path, bak);
}

/// 保存前规范化：账号去重、每个任务的时间表与参数范围、任务 id 唯一。
/// 校验失败返回面向用户的错误文案。
pub fn sanitize(cfg: &mut AppConfig) -> Result<(), String> {
    cfg.schema = SCHEMA_VERSION;
    cfg.sleep_gap_secs = cfg.sleep_gap_secs.min(MAX_GAP_SECS);

    // 窗口尺寸钳制。存了 0 或超小值时窗口会缩成一个点，而用户没有任何手段
    // 把它调回来（设置界面本身在窗口里）—— 这是必须挡在写盘之前的一道。
    cfg.window.width = cfg.window.width.clamp(MIN_WIN_W, MAX_WIN_W);
    cfg.window.height = cfg.window.height.clamp(MIN_WIN_H, MAX_WIN_H);

    let mut seen_users = HashSet::new();
    for a in &mut cfg.accounts {
        a.user = crate::zepp::auth::normalize_user(&a.user);
    }
    cfg.accounts.retain(|a| seen_users.insert(a.user.clone()));

    // 同一个 id 只保留第一个：id 是 marker/日志的主键，重复会让两边互相覆盖
    let mut seen_ids = HashSet::new();
    cfg.tasks.retain(|t| seen_ids.insert(t.id.clone()));
    for t in &mut cfg.tasks {
        sanitize_task(t)?;
    }
    Ok(())
}

fn sanitize_task(t: &mut TaskConfig) -> Result<(), String> {
    t.id = t.id.trim().to_string();
    if t.id.is_empty() {
        // 没有 id 就无法持久化状态，退回类型 id（同类任务只有一个时才安全）
        t.id = t.spec.kind_id().to_string();
    }
    t.name = t.name.trim().to_string();
    if t.name.is_empty() {
        t.name = t.spec.label().to_string();
    }

    // 越界星期直接剔除；全被剔光时退回"每天"，否则会永久不执行且看不出原因
    t.schedule.weekdays.retain(|d| *d <= 6);
    t.schedule.weekdays.sort_unstable();
    t.schedule.weekdays.dedup();
    if t.schedule.weekdays.is_empty() {
        t.schedule.weekdays = default_weekdays();
    }

    let before = t.schedule.times.len();
    t.schedule
        .times
        .retain(|s| crate::scheduler::parse_hhmm(s).is_some());
    if before > 0 && t.schedule.times.is_empty() {
        return Err(format!(
            "「{}」的执行时间格式不正确，请用 HH:MM，例如 08:30",
            t.name
        ));
    }
    t.schedule.times.sort();
    t.schedule.times.dedup();

    t.schedule.jitter_mins = t.schedule.jitter_mins.min(MAX_JITTER_MINS);

    match &mut t.spec {
        TaskSpec::ZeppStep {
            min_step, max_step, ..
        } => {
            if *min_step > *max_step {
                std::mem::swap(min_step, max_step);
            }
            *min_step = (*min_step).min(MAX_STEP_LIMIT);
            *max_step = (*max_step).min(MAX_STEP_LIMIT);
        }
    }
    Ok(())
}

/// 保存前补回被清空的密码。
/// `get_config` 不再把密码发给前端，前端回传的 password 恒为空串；
/// 若直接落盘，任何一次保存（改步数、改时间）都会把密码抹掉。
pub fn merge_missing_passwords(target: &mut AppConfig, source: &AppConfig) {
    for a in &mut target.accounts {
        if a.password.is_empty()
            && let Some(prev) = source.accounts.iter().find(|x| x.user == a.user)
        {
            a.password.clone_from(&prev.password);
        }
    }
}

/// 前端展示用：账号密码脱敏。按字符切，避免中文/emoji 落在字节边界外 panic。
pub fn mask_user(user: &str) -> String {
    let chars: Vec<char> = user.chars().collect();
    if chars.len() <= 5 {
        return "***".into();
    }
    let head: String = chars[..3].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{}***{}", head, tail)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 走一遍真实的「解密 -> 迁移 -> 反序列化」路径，而不是直接 from_slice，
    /// 否则迁移逻辑写得对不对根本测不到。
    fn load_from_json(json: &str) -> AppConfig {
        let mut val: serde_json::Value = serde_json::from_str(json).unwrap();
        migrate_legacy(&mut val);
        serde_json::from_value(val).unwrap()
    }

    #[test]
    fn defaults_are_reasonable() {
        let c = AppConfig::default();
        assert_eq!(c.tasks.len(), 1);
        let (lo, hi, verify) = c.tasks[0].spec.step_range().unwrap();
        assert_eq!((lo, hi), (18000, 25000));
        assert!(verify);
        assert!(c.autostart);
        assert_eq!(c.tasks[0].schedule.times.len(), 3);
    }

    #[test]
    fn mask_user_handles_non_ascii_without_panic() {
        // 历史上按字节切片，中文账号会落在字符中间直接 panic
        assert_eq!(mask_user("张三丰"), "***");
        assert_eq!(mask_user("测试账号甲乙"), "测试账***账号甲乙");
        assert_eq!(mask_user("1914520160@qq.com"), "191***.com");
    }

    #[test]
    fn legacy_config_migrates_to_one_zepp_task_with_exact_times() {
        // v1 落盘的真实形状：没有 schema，时间表在顶层。
        // 迁移必须一字不差地把时间/星期/抖动/步数带进新任务，
        // 否则升级后第一件事就是「执行时间变了、步数区间变了」。
        let json = r#"{"accounts":[{"user":"a@b.c","password":"p"}],
            "min_step":20000,"max_step":26000,"run_times":["07:15","21:05"],
            "sleep_gap_secs":20,"verify":false,"autostart":false,
            "jitter_mins":25,"weekdays":[1,3,5]}"#;
        let c = load_from_json(json);

        assert_eq!(c.schema, SCHEMA_VERSION);
        assert_eq!(c.tasks.len(), 1, "旧配置应恰好迁移出一条任务");
        let t = &c.tasks[0];
        assert_eq!(t.id, ZEPP_STEP_ID);
        assert_eq!(
            t.schedule.times,
            vec!["07:15".to_string(), "21:05".to_string()]
        );
        assert_eq!(t.schedule.weekdays, vec![1, 3, 5]);
        assert_eq!(t.schedule.jitter_mins, 25);
        assert_eq!(t.spec.step_range(), Some((20000, 26000, false)));
        assert!(!c.autostart, "自启开关不能因为迁移而丢");
        assert_eq!(c.sleep_gap_secs, 20);
        assert_eq!(c.accounts.len(), 1, "账号不能因为迁移而丢");
    }

    #[test]
    fn legacy_config_without_times_gets_defaults() {
        let c = load_from_json(r#"{"accounts":[]}"#);
        assert_eq!(c.tasks.len(), 1);
        assert_eq!(c.tasks[0].schedule.times.len(), 3);
    }

    #[test]
    fn new_config_with_no_tasks_does_not_resurrect_one() {
        // 关键回归：用户主动删光任务后保存，重启不能凭空多出一条刷步任务。
        // 判定依据必须是 schema 版本，不能是「tasks 为空」。
        let json = r#"{"schema":2,"accounts":[],"tasks":[],"sleep_gap_secs":15,"autostart":true}"#;
        let c = load_from_json(json);
        assert!(c.tasks.is_empty(), "删光的任务不能被迁移逻辑复活");
    }

    #[test]
    fn legacy_migration_keeps_existing_tasks() {
        // 手工改过的旧文件里可能已经有 tasks；迁移只能"补"，不能覆盖
        let json = r#"{"run_times":["09:00"],"tasks":[{"id":"custom","name":"签到","enabled":true,
            "schedule":{"times":["10:00"],"weekdays":[1],"jitter_mins":0},
            "kind":"zepp-step","min_step":1,"max_step":2,"verify":true}]}"#;
        let c = load_from_json(json);
        assert_eq!(c.tasks.len(), 2, "原有任务要保留");
        assert!(c.tasks.iter().any(|t| t.id == "custom"));
        assert!(c.tasks.iter().any(|t| t.id == ZEPP_STEP_ID));
    }

    #[test]
    fn task_spec_roundtrips_through_flatten() {
        // TaskSpec 用 #[serde(flatten)] 平铺成 kind + 参数，
        // 这个组合在 serde 里容易踩坑，必须有往返测试兜住
        let t = TaskConfig::default_zepp_step();
        let json = serde_json::to_string(&t).unwrap();
        assert!(json.contains("\"kind\":\"zepp-step\""));
        let back: TaskConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back, t);
    }

    #[test]
    fn sanitize_swaps_reversed_range_and_clamps() {
        let mut c = AppConfig {
            sleep_gap_secs: 99_999,
            ..Default::default()
        };
        // TaskSpec 目前只有一个变体，所以这里是确定的解构而不是 if let；
        // 将来加变体时 clippy 会提醒改成 match
        let TaskSpec::ZeppStep {
            min_step, max_step, ..
        } = &mut c.tasks[0].spec;
        *min_step = 30_000;
        *max_step = 25_000;
        sanitize(&mut c).unwrap();
        assert_eq!(c.sleep_gap_secs, MAX_GAP_SECS);
        assert_eq!(c.tasks[0].spec.step_range(), Some((25_000, 30_000, true)));
    }

    #[test]
    fn sanitize_rejects_all_invalid_times() {
        let mut c = AppConfig::default();
        c.tasks[0].schedule.times = vec!["abc".into(), "25:00".into()];
        assert!(sanitize(&mut c).is_err(), "全非法时间应报错而不是静默清空");
    }

    #[test]
    fn sanitize_drops_only_invalid_times_and_dedups_accounts() {
        let mut c = AppConfig::default();
        c.tasks[0].schedule.times = vec!["08:30".into(), "abc".into(), "08:30".into()];
        c.accounts = vec![
            Account {
                user: "13800138000".into(),
                password: "a".into(),
                enabled: true,
            },
            Account {
                user: "+8613800138000".into(),
                password: "b".into(),
                enabled: true,
            },
        ];
        sanitize(&mut c).unwrap();
        assert_eq!(c.tasks[0].schedule.times, vec!["08:30".to_string()]);
        assert_eq!(c.accounts.len(), 1, "同一手机号的不同写法应去重");
        assert_eq!(c.accounts[0].user, "+8613800138000");
    }

    #[test]
    fn sanitize_clamps_jitter_and_falls_back_to_all_weekdays() {
        // 抖动超过上限会越过下一个执行点；星期全非法会让调度永久不触发，
        // 两者都必须在保存这一层被挡住，不能指望前端。
        let mut c = AppConfig::default();
        c.tasks[0].schedule.jitter_mins = 9_999;
        c.tasks[0].schedule.weekdays = vec![9, 42];
        sanitize(&mut c).unwrap();
        assert_eq!(c.tasks[0].schedule.jitter_mins, MAX_JITTER_MINS);
        assert_eq!(c.tasks[0].schedule.weekdays, vec![0, 1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn sanitize_dedups_weekdays_and_task_ids() {
        let mut c = AppConfig::default();
        c.tasks[0].schedule.weekdays = vec![5, 1, 5, 3];
        let mut dup = c.tasks[0].clone();
        dup.name = "重复任务".into();
        c.tasks.push(dup);
        sanitize(&mut c).unwrap();
        assert_eq!(c.tasks[0].schedule.weekdays, vec![1, 3, 5]);
        assert_eq!(c.tasks.len(), 1, "同 id 任务必须去重，否则 marker 互相覆盖");
    }

    #[test]
    fn sanitize_fills_blank_name_and_id() {
        let mut c = AppConfig::default();
        c.tasks[0].id = "  ".into();
        c.tasks[0].name = "  ".into();
        sanitize(&mut c).unwrap();
        assert_eq!(c.tasks[0].id, ZEPP_STEP_ID);
        assert_eq!(c.tasks[0].name, "刷步");
    }

    #[test]
    fn merge_missing_passwords_keeps_saved_secret() {
        // get_config 不再下发密码，前端回传的 password 恒为空。
        // 如果没有补回逻辑，改一次步数就会把密码抹成空，token 失效后无法自动重登。
        let source = AppConfig {
            accounts: vec![
                Account {
                    user: "1914520160@qq.com".into(),
                    password: "saved-pwd".into(),
                    enabled: true,
                },
                Account {
                    user: "+8613800138000".into(),
                    password: "other-pwd".into(),
                    enabled: true,
                },
            ],
            ..Default::default()
        };
        let mut target = AppConfig {
            accounts: vec![
                Account {
                    user: "1914520160@qq.com".into(),
                    password: String::new(),
                    enabled: true,
                },
                Account {
                    user: "+8613800138000".into(),
                    password: "user-typed-new".into(),
                    enabled: true,
                },
            ],
            ..Default::default()
        };

        merge_missing_passwords(&mut target, &source);

        assert_eq!(
            target.accounts[0].password, "saved-pwd",
            "空密码应补回磁盘上的旧值"
        );
        assert_eq!(
            target.accounts[1].password, "user-typed-new",
            "用户新输入的密码不能被覆盖"
        );
    }

    #[test]
    fn merge_missing_passwords_ignores_unknown_account() {
        let source = AppConfig {
            accounts: vec![],
            ..Default::default()
        };
        let mut target = AppConfig {
            accounts: vec![Account {
                user: "new@x.com".into(),
                password: String::new(),
                enabled: true,
            }],
            ..Default::default()
        };
        merge_missing_passwords(&mut target, &source);
        assert_eq!(
            target.accounts[0].password, "",
            "新账号没有旧值可补，保持空"
        );
    }

    #[test]
    fn corrupt_config_is_quarantined_not_silently_kept() {
        let dir = std::env::temp_dir().join(format!("stepbot_cfg_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.dat");
        std::fs::write(&p, b"not-a-valid-ciphertext").unwrap();

        let cfg = load(&dir);
        assert!(cfg.accounts.is_empty());
        assert!(!p.exists(), "损坏文件应被移走留档");
        let kept = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("config.corrupt-")
            });
        assert!(kept, "应留下 config.corrupt-* 留档");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_config_without_window_field_still_loads() {
        // 加 window 字段时刻意没有升 SCHEMA_VERSION：升版本会让 migrate_legacy
        // 对已经迁移过的配置再跑一遍 legacy 合成，凭空复活一条用户删掉的任务。
        // 这条测试锁住「只加字段不升版本」这个决定。
        let json = r#"{"schema":2,"accounts":[],"tasks":[],"sleep_gap_secs":15,"autostart":true}"#;
        let c = load_from_json(json);
        assert_eq!(c.schema, SCHEMA_VERSION, "加字段不应改变 schema 版本");
        assert_eq!(c.window.width, 980, "缺省应回到默认尺寸");
        assert_eq!(c.window.height, 760);
        assert_eq!(c.window.x, None, "没有记忆位置时应交给系统定位");
        assert!(!c.window.maximized);
    }

    #[test]
    fn sanitize_clamps_window_geometry() {
        // 存了 0 或超小值会让窗口缩成一个点 —— 而设置界面本身在窗口里，
        // 用户没有任何手段把它调回来。这道钳制必须在写盘之前生效。
        let mut c = AppConfig::default();
        c.window.width = 0;
        c.window.height = 99_999;
        sanitize(&mut c).unwrap();
        assert_eq!(c.window.width, MIN_WIN_W);
        assert_eq!(c.window.height, MAX_WIN_H);
    }
}
