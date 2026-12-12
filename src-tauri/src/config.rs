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
/// 站点签到任务的类型 id。任务 id 默认从它派生（`site-checkin`、`site-checkin-2`…）。
pub const SITE_CHECKIN_ID: &str = "site-checkin";

/// 站点授权的引用记录。**不含任何凭据**：续登用的会话在隔离的浏览器配置目录里
/// （见 `checkin::browser`），这里只记「哪个模板、哪个账号、哪种登录方式」。
/// 任务、日志、登记都只引用 `id`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteConnection {
    pub id: String,
    /// 模板 id
    pub template: String,
    /// 登录方式 id，如 `github`
    pub login_method: String,
    /// 站点账号标识：用来核对登录的是不是绑定的那个账号，也用于按账号去重
    pub account_id: String,
    /// 脱敏的账号标签，只用于展示
    pub account_label: String,
    /// 授权状态：`ok` / `needs-auth`
    #[serde(default = "default_auth_state")]
    pub auth_state: String,
    /// 首次绑定时浏览器的 UA 与 Client Hints，自动执行时原样带上，
    /// 避免授权来源把后台登录当成另一台设备。
    #[serde(default)]
    pub user_agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ua_ch: Option<serde_json::Value>,
    /// 绑定时间，Unix 秒
    pub bound_at: i64,
    /// 因为这个授权的问题被系统暂停的任务。重新授权成功后原样恢复 ——
    /// 模板约定的是「授权后继续定时执行」，而不是让用户挨个手动打开。
    #[serde(default)]
    pub paused_tasks: Vec<String>,
}

pub const AUTH_OK: &str = "ok";
pub const AUTH_NEEDS_REAUTH: &str = "needs-auth";

impl SiteConnection {
    pub fn needs_auth(&self) -> bool {
        self.auth_state == AUTH_NEEDS_REAUTH
    }
}

fn default_auth_state() -> String {
    AUTH_OK.to_string()
}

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

impl Schedule {
    /// 签到任务的默认时间表：每天一次。
    ///
    /// 签到一天只有一次意义。沿用刷步的一天三次也出不了错（多出的触发会被去重
    /// 跳过），但日志里会多出两条「已跳过」，白占位置还容易让人误会。
    pub fn default_checkin() -> Self {
        Self {
            times: vec!["09:00".into()],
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
    /// 站点签到：按模板到指定站点，用已绑定的站点授权完成签到。
    ///
    /// 任务只持有授权的**引用**；会话本身不进配置。
    SiteCheckin {
        /// 模板 id，如 `agentrouter.daily-login`
        #[serde(default)]
        template: String,
        /// 站点授权引用（[`SiteConnection::id`]）
        #[serde(default)]
        connection: String,
    },
}

impl TaskSpec {
    /// 面向用户的类型名，用于日志/任务列表展示。
    pub fn label(&self) -> &'static str {
        match self {
            Self::ZeppStep { .. } => "刷步",
            Self::SiteCheckin { .. } => "签到",
        }
    }

    pub fn kind_id(&self) -> &'static str {
        match self {
            Self::ZeppStep { .. } => ZEPP_STEP_ID,
            Self::SiteCheckin { .. } => SITE_CHECKIN_ID,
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
            Self::SiteCheckin { .. } => None,
        }
    }

    /// 站点签到的（模板 id, 授权引用）；其它类型返回 None。
    pub fn checkin_ref(&self) -> Option<(&str, &str)> {
        match self {
            Self::SiteCheckin {
                template,
                connection,
            } => Some((template, connection)),
            Self::ZeppStep { .. } => None,
        }
    }

    /// 该任务能否在没有 Zepp 账号的情况下执行。签到任务按自己的站点授权判断，
    /// 所以只有站点账号的用户也可以创建和执行签到。
    pub fn needs_zepp_account(&self) -> bool {
        matches!(self, Self::ZeppStep { .. })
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
    /// 站点授权列表。只加字段不升 schema 版本，理由同 `window`。
    #[serde(default)]
    pub site_connections: Vec<SiteConnection>,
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
            site_connections: Vec::new(),
            sleep_gap_secs: default_gap(),
            autostart: true,
            window: WindowPrefs::default(),
        }
    }
}

pub fn data_file(data_dir: &Path) -> PathBuf {
    data_dir.join("config.dat")
}

/// 这次运行里读不出来的配置文件（按路径记，测试各用各的临时目录，互不影响）。
///
/// 读不出来却继续用默认配置运行，下一次保存就会把真实配置覆盖掉 —— 账号、任务
/// 全没。所以置位之后拒绝写入，直到重启后能正常读出。
static WRITE_BLOCKED: std::sync::LazyLock<std::sync::Mutex<HashSet<PathBuf>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(HashSet::new()));

/// 读配置文件被占用时重试几次、每次隔多久。
const READ_ATTEMPTS: u32 = 5;
const READ_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(100);

fn writes_blocked(path: &Path) -> bool {
    WRITE_BLOCKED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(path)
}

/// 这次运行的配置是否只读（见 [`LoadNote::Unreadable`]）。界面据此告诉用户
/// 「修改不会保存」，而不是让他改完才发现没存上。
pub fn readonly(data_dir: &Path) -> bool {
    writes_blocked(&data_file(data_dir))
}

/// 保存配置（加密 + 原子写入，避免写到一半断电丢全部账号）。
pub fn save(data_dir: &Path, config: &AppConfig) -> Result<()> {
    if let Some(reason) = readonly_reason(data_dir) {
        return Err(reason);
    }
    let plain = serde_json::to_vec(config).context("序列化配置失败")?;
    let enc = store::encrypt(&plain)?;
    crate::atomic::write(&data_file(data_dir), enc.as_bytes()).context("写入配置文件失败")
}

/// 配置只读时，每次保存失败给出的话。
fn readonly_reason(data_dir: &Path) -> Option<anyhow::Error> {
    writes_blocked(&data_file(data_dir)).then(|| {
        anyhow::anyhow!(
            "配置文件读不出来，为避免覆盖原有数据，这次运行不会保存修改。请重启软件；\
             如果还是这样，请检查 {} 是否被其它程序占用",
            data_file(data_dir).display()
        )
    })
}

/// 读配置时出的状况，以及做过的补救。需要让用户知道的那些。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadNote {
    /// 配置文件读不出来（被别的程序占着、没有权限）。为避免把它覆盖掉，
    /// 这次运行不写配置。
    Unreadable(String),
    /// 配置文件解不开或读不懂：原文件已原样留档，当前从默认配置开始。
    Corrupt(PathBuf),
    /// 旧版本读不懂这份配置、把它当成损坏留了档；已经把它找回来。
    Recovered(PathBuf),
}

impl LoadNote {
    /// 给用户看的一句话。
    pub fn describe(&self) -> String {
        match self {
            Self::Unreadable(error) => format!(
                "配置文件读不出来（{error}）。为避免覆盖原有数据，这次运行的修改不会保存；\
                 请重启软件，如果还是这样，请检查它是否被其它程序占用"
            ),
            Self::Corrupt(kept) => format!(
                "配置文件无法读取，已原样留档为 {}；当前使用默认配置",
                kept.display()
            ),
            Self::Recovered(from) => format!(
                "已从 {} 找回被旧版本留档的配置，账号、任务与站点授权都已恢复",
                from.display()
            ),
        }
    }
}

/// 读配置；文件不存在返回默认配置（不覆盖原文件）。
pub fn load(data_dir: &Path) -> AppConfig {
    load_reported(data_dir).0
}

/// [`load`] 的带说明版本：读取时出了什么状况、做过了什么补救。
///
/// 解密或解析失败时把原文件留档为 `config.corrupt-<时间戳>` 再返回默认值，
/// 避免下一次保存把损坏前的数据彻底覆盖掉。
pub fn load_reported(data_dir: &Path) -> (AppConfig, Vec<LoadNote>) {
    let path = data_file(data_dir);
    let mut notes = Vec::new();
    let live = match read_config(&path) {
        ReadOutcome::Found(raw) => match decode(&raw) {
            Some(cfg) => cfg,
            None => {
                notes.extend(quarantine(&path, "config").map(LoadNote::Corrupt));
                AppConfig::default()
            }
        },
        ReadOutcome::Missing => AppConfig::default(),
        ReadOutcome::Unavailable(error) => {
            WRITE_BLOCKED
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(path);
            notes.push(LoadNote::Unreadable(error));
            // 读不出来就也写不进去：找回留档的事交给下一次启动
            return (AppConfig::default(), notes);
        }
    };
    // 现在的配置里没有任何账号和签到数据，而目录里可能留着一份旧版本读不懂的配置
    let live = if has_no_user_data(&live) && !writes_blocked(&path) {
        match reclaim_misjudged(data_dir, &live) {
            Some((from, recovered)) => {
                notes.push(LoadNote::Recovered(from));
                recovered
            }
            None => live,
        }
    } else {
        live
    };
    (live, notes)
}

/// 解密 → 旧格式迁移 → 反序列化。任何一步失败都返回 `None`。
fn decode(raw: &[u8]) -> Option<AppConfig> {
    let text = String::from_utf8_lossy(raw);
    store::decrypt(&text).ok().and_then(|plain| {
        let mut val: serde_json::Value = serde_json::from_slice(&plain).ok()?;
        migrate_legacy(&mut val);
        serde_json::from_value::<AppConfig>(val).ok()
    })
}

/// 读配置文件的结果。「找不到」与「读不了」是两回事：找不到是全新安装，
/// 默认配置就是对的；读不了（被别的程序占着、没有权限）时默认配置只是个替身，
/// 不能让它落到盘上。
enum ReadOutcome {
    Found(Vec<u8>),
    Missing,
    Unavailable(String),
}

/// 被占用常常是瞬时的（杀毒软件正在扫描、同步工具正在读）。稍等重试几次，
/// 仍然读不出来才当成真的读不了。
fn read_config(path: &Path) -> ReadOutcome {
    let mut attempt = 0;
    loop {
        match fs::read(path) {
            Ok(raw) => return ReadOutcome::Found(raw),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return ReadOutcome::Missing,
            Err(e) => {
                attempt += 1;
                if attempt >= READ_ATTEMPTS {
                    return ReadOutcome::Unavailable(e.to_string());
                }
                std::thread::sleep(READ_RETRY_DELAY);
            }
        }
    }
}

/// 配置里有没有用户填进来的东西。只有出厂的刷步任务、没有账号、没有站点授权，
/// 就等于一份「空壳」 —— 被它盖掉不损失任何东西。
fn has_no_user_data(cfg: &AppConfig) -> bool {
    cfg.accounts.is_empty()
        && cfg.site_connections.is_empty()
        && cfg
            .tasks
            .iter()
            .all(|t| matches!(t.spec, TaskSpec::ZeppStep { .. }))
}

/// 旧版本读不懂这份配置时会发生什么：它把配置留档成 `config.corrupt-<时间戳>`，
/// 然后从默认配置重新开始。典型场景是装了带站点签到的新版本之后，又降级回
/// 不认识签到的旧版本 —— 账号、任务、站点授权一夜之间「没了」。
///
/// 回到新版本之后，只要现在的配置是个空壳，就把留档的那份找回来。只认
/// 「这一版读得懂、且带着站点签到数据」的留档：旧版本读不懂的恰恰是这些数据，
/// 所以这种留档只可能是被旧版本误判的，不会把真正损坏的文件复活。
/// 留档原样保留，不删。
fn reclaim_misjudged(data_dir: &Path, live: &AppConfig) -> Option<(PathBuf, AppConfig)> {
    let mut kept: Vec<(i64, PathBuf)> = fs::read_dir(data_dir)
        .ok()?
        .filter_map(|e| {
            let e = e.ok()?;
            let ts = e
                .file_name()
                .to_string_lossy()
                .strip_prefix("config.corrupt-")?
                .parse::<i64>()
                .ok()?;
            Some((ts, e.path()))
        })
        .collect();
    // 留过不止一次就从最新的开始试
    kept.sort_by_key(|(ts, _)| std::cmp::Reverse(*ts));
    for (_, file) in kept {
        let Ok(raw) = fs::read(&file) else {
            continue;
        };
        let Some(found) = decode(&raw) else {
            continue;
        };
        let has_checkin = !found.site_connections.is_empty()
            || found.tasks.iter().any(|t| t.spec.checkin_ref().is_some());
        if !has_checkin {
            continue;
        }
        let mut recovered = found;
        // 窗口几何用现在的：留档里的可能早就过时了
        recovered.window = live.window.clone();
        // 立刻落盘，找回来的东西不会再因为一次重启丢掉
        let _ = save(data_dir, &recovered);
        return Some((file, recovered));
    }
    None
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

/// 把无法解析的文件改名留档（保留原始密文，便于人工恢复）。返回留档路径。
fn quarantine(path: &std::path::Path, prefix: &str) -> Option<PathBuf> {
    if !path.exists() {
        return None;
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let bak = path.with_file_name(format!("{}.corrupt-{}", prefix, ts));
    fs::rename(path, &bak).ok()?;
    Some(bak)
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

    // 站点授权同理：id 是任务与登记的引用键。没有 id 的条目无法被引用，直接丢弃。
    let mut seen_conns = HashSet::new();
    cfg.site_connections
        .retain(|c| !c.id.trim().is_empty() && seen_conns.insert(c.id.clone()));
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
        // 授权引用可以指向一个已不存在的连接（用户解绑后），此时任务显示「待授权」。
        // 这里只拦「根本没有引用」的脏数据。
        TaskSpec::SiteCheckin {
            template,
            connection,
        } => {
            *template = template.trim().to_string();
            *connection = connection.trim().to_string();
            if template.is_empty() || connection.is_empty() {
                return Err(format!("「{}」缺少签到模板或站点授权", t.name));
            }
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

/// 前端展示用：账号脱敏。按字符切，避免中文/emoji 落在字节边界外 panic。
///
/// 露出的部分有上限：两端各露「长度 ÷ 4」个字符（1 到 3 个），较长的尾部多留一位。
/// 以前固定露「前 3 后 4」，六七个字符的昵称等于原样显示 —— 而站点账号
/// 恰恰多半是这种短昵称。手机号是例外（一串数字本身就是用来认的），
/// 仍然露前 3 后 4；邮箱也还认得出来（`som***.com`）。
pub fn mask_user(user: &str) -> String {
    let chars: Vec<char> = user.chars().collect();
    let len = chars.len();
    if len <= 4 {
        return "***".into();
    }
    let keep = (len / 4).clamp(1, 3);
    let (head_n, tail_n) = if len >= 13 { (keep, 4) } else { (keep, keep) };
    let (head_n, tail_n) = if len >= 11 && chars.iter().all(|c| c.is_ascii_digit()) {
        (3, 4)
    } else {
        (head_n, tail_n)
    };
    let head: String = chars[..head_n].iter().collect();
    let rest: String = chars[len - tail_n..].iter().collect();
    format!("{head}***{rest}")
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
        assert_eq!(mask_user("1914520160@qq.com"), "191***.com");
    }

    /// 短昵称不能等于原样显示。以前固定露「前 3 后 4」，六七个字符的昵称
    /// 整个都露在外面 —— 而站点账号恰恰多半是这种短昵称。
    #[test]
    fn mask_user_never_reveals_a_short_name() {
        for name in ["alice", "bobcat", "alicexy", "测试账号甲乙"] {
            let masked = mask_user(name);
            assert!(!masked.contains(name), "{name} 不能原样出现");
            // 两端合计至少藏起一半
            let shown = masked.chars().filter(|c| *c != '*').count();
            assert!(
                shown * 2 <= name.chars().count(),
                "{name} → {masked}：露出的太多"
            );
        }
        assert_eq!(mask_user("alice"), "a***e");
        assert_eq!(mask_user("alicexy"), "a***y");
        // 手机号、邮箱这类长账号仍然认得出来
        assert_eq!(mask_user("13800138000"), "138***8000");
        assert_eq!(mask_user("1914520160@qq.com"), "191***.com");
        assert_eq!(mask_user("someone"), "s***e");
    }

    /// 配置文件被别的程序占着：以前任何读失败都当成「文件不存在」，拿出默认配置
    /// 继续跑，下一次保存就把真实配置覆盖了。现在重试几次仍读不到就禁止写入，
    /// 文件原样不动。
    #[cfg(windows)]
    #[test]
    fn unreadable_config_blocks_writes_instead_of_overwriting() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = std::env::temp_dir().join(format!("timerbox_cfglock_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut cfg = AppConfig::default();
        cfg.accounts.push(Account {
            user: "13800138000".into(),
            password: "secret".into(),
            enabled: true,
        });
        save(&dir, &cfg).unwrap();
        let before = std::fs::read(data_file(&dir)).unwrap();

        // 以「不许别人读」的方式占住文件
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(data_file(&dir))
            .unwrap();
        let (loaded, notes) = load_reported(&dir);
        assert!(
            matches!(notes.as_slice(), [LoadNote::Unreadable(_)]),
            "{notes:?}"
        );
        assert!(loaded.accounts.is_empty(), "读不出来时用的是替身配置");
        assert!(readonly(&dir));

        // 替身配置不能落盘：保存被拒绝，文件一个字节都没变
        let error = save(&dir, &loaded).expect_err("读不出来时不许覆盖");
        assert!(error.to_string().contains("不会保存修改"), "{error}");
        drop(held);
        assert_eq!(std::fs::read(data_file(&dir)).unwrap(), before);
        // 重新读得到之后，真实配置还在
        assert_eq!(load(&dir).accounts.len(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 配置真的坏了：原样留档，并且把「留在哪」告诉用户。
    #[test]
    fn corrupt_config_is_kept_and_reported() {
        let dir = std::env::temp_dir().join(format!("timerbox_cfgbad_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(data_file(&dir), b"not a config at all").unwrap();

        let (loaded, notes) = load_reported(&dir);
        assert!(loaded.accounts.is_empty());
        let [LoadNote::Corrupt(kept)] = notes.as_slice() else {
            panic!("应报告留档: {notes:?}");
        };
        assert!(kept.exists(), "原文件要原样留着");
        assert!(!data_file(&dir).exists());
        assert!(
            LoadNote::Corrupt(kept.clone())
                .describe()
                .contains(&kept.display().to_string())
        );
        // 留档不是「旧版本读不懂的配置」：读不出来就不会被找回
        assert!(notes.is_empty() || !matches!(notes[0], LoadNote::Recovered(_)));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 装了带站点签到的新版本之后降级回旧版本：旧版本读不懂配置，把它当成
    /// 损坏留档，然后从默认配置重来。回到新版本时要能找回来。
    #[test]
    fn config_misjudged_by_an_older_version_is_reclaimed() {
        let dir = std::env::temp_dir().join(format!("timerbox_cfgrecl_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let real = AppConfig {
            accounts: vec![Account {
                user: "13800138000".into(),
                password: "secret".into(),
                enabled: true,
            }],
            site_connections: vec![SiteConnection {
                id: "c1".into(),
                template: "agentrouter.daily-login".into(),
                login_method: "github".into(),
                account_id: "42".into(),
                account_label: "ab***wxyz".into(),
                auth_state: AUTH_OK.into(),
                user_agent: "UA".into(),
                ua_ch: None,
                bound_at: 1,
                paused_tasks: Vec::new(),
            }],
            tasks: vec![TaskConfig {
                id: "site-checkin".into(),
                name: "每日签到".into(),
                enabled: true,
                schedule: Schedule::default_checkin(),
                spec: TaskSpec::SiteCheckin {
                    template: "agentrouter.daily-login".into(),
                    connection: "c1".into(),
                },
            }],
            ..Default::default()
        };
        save(&dir, &real).unwrap();
        // 旧版本做过的事：读不懂 → 留档 → 写了一份默认配置
        let kept = dir.join("config.corrupt-1700000000");
        std::fs::rename(data_file(&dir), &kept).unwrap();
        let mut shell = AppConfig::default();
        shell.window.width = 1234;
        save(&dir, &shell).unwrap();

        let (loaded, notes) = load_reported(&dir);
        assert_eq!(
            notes,
            vec![LoadNote::Recovered(kept.clone())],
            "空壳配置应被留档的那份换回来"
        );
        assert_eq!(loaded.accounts.len(), 1, "账号要回来");
        assert_eq!(loaded.site_connections.len(), 1, "站点授权要回来");
        assert_eq!(
            loaded.tasks[0].spec.checkin_ref(),
            Some(("agentrouter.daily-login", "c1"))
        );
        assert_eq!(loaded.window.width, 1234, "窗口几何用现在的");
        assert!(kept.exists(), "留档原样保留，不删");
        assert_eq!(load(&dir).accounts.len(), 1, "找回的结果已经落盘");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// 现在的配置里有用户的数据，就不动它；留档里没有站点签到数据的也不找回
    /// （那种留档是别的缘由留下的，不是「旧版本读不懂」）。
    #[test]
    fn nothing_is_reclaimed_over_user_data_or_without_checkin_data() {
        let dir = std::env::temp_dir().join(format!("timerbox_cfgkeep_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut real = AppConfig::default();
        real.accounts.push(Account {
            user: "13800138000".into(),
            password: "secret".into(),
            enabled: true,
        });
        save(&dir, &real).unwrap();
        fs::rename(data_file(&dir), dir.join("config.corrupt-1700000000")).unwrap();

        // 用户在旧版本里重新填了账号：以他现在的为准
        let mut edited = AppConfig::default();
        edited.accounts.push(Account {
            user: "13900139000".into(),
            password: "new".into(),
            enabled: true,
        });
        save(&dir, &edited).unwrap();
        let (_, notes) = load_reported(&dir);
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(load(&dir).accounts[0].user, "13900139000");

        // 空壳配置 + 一份只有刷步账号的留档：旧版本读得懂它，不会是误判
        save(&dir, &AppConfig::default()).unwrap();
        let (_, notes) = load_reported(&dir);
        assert!(notes.is_empty(), "{notes:?}");
        assert!(load(&dir).accounts.is_empty());
        std::fs::remove_dir_all(&dir).ok();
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
        // 默认配置的第一个任务一定是刷步，所以这里用解构直接取出来；
        // 将来默认配置变了，这个断言会先于测试失败。
        let TaskSpec::ZeppStep {
            min_step, max_step, ..
        } = &mut c.tasks[0].spec
        else {
            panic!("默认配置的第一个任务应是刷步");
        };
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

    fn checkin_task(template: &str, connection: &str) -> TaskConfig {
        TaskConfig {
            id: "site-checkin".into(),
            name: "AgentRouter 签到".into(),
            enabled: true,
            schedule: Schedule::default(),
            spec: TaskSpec::SiteCheckin {
                template: template.into(),
                connection: connection.into(),
            },
        }
    }

    /// 站点签到任务与刷步任务并存时，落盘再读回必须一字不差：
    /// `kind` 判别字段、授权引用都不能丢，否则重启后任务变成别的东西或找不授权。
    #[test]
    fn site_checkin_and_zepp_tasks_roundtrip_together() {
        let mut c = AppConfig::default();
        c.tasks
            .push(checkin_task("agentrouter.daily-login", "conn-1"));
        c.site_connections = vec![SiteConnection {
            id: "conn-1".into(),
            template: "agentrouter.daily-login".into(),
            login_method: "github".into(),
            account_id: "42".into(),
            account_label: "ghi***jklm".into(),
            auth_state: AUTH_OK.into(),
            user_agent: "Mozilla/5.0 Edg/158".into(),
            ua_ch: None,
            bound_at: 1,
            paused_tasks: Vec::new(),
        }];
        let json = serde_json::to_string(&c).unwrap();
        assert!(json.contains("\"kind\":\"zepp-step\""));
        assert!(json.contains("\"kind\":\"site-checkin\""));
        let back: AppConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(
            serde_json::to_value(&back).unwrap(),
            serde_json::to_value(&c).unwrap(),
            "读回的配置应与写出的逐字段一致"
        );
        assert_eq!(
            back.tasks[1].spec.checkin_ref(),
            Some(("agentrouter.daily-login", "conn-1"))
        );
        assert_eq!(back.tasks[1].spec.kind_id(), SITE_CHECKIN_ID);
        assert_eq!(back.tasks[1].spec.label(), "签到");
        assert!(back.tasks[1].spec.step_range().is_none());
        // 任务只持有引用：配置里不出现任何会话或令牌字段
        assert!(!json.contains("cookie") && !json.contains("token"));
    }

    /// 升级兼容：0.2.2 写出的配置没有 site_connections 字段，也全是刷步任务。
    /// 读进来连接列表为空、任务照旧 —— 不能因为加了新类型就让旧配置被判为损坏。
    #[test]
    fn pre_checkin_config_loads_unchanged() {
        let c = load_from_json(
            r#"{"schema":2,"accounts":[{"user":"a@b.c","password":"p"}],
               "tasks":[{"id":"zepp-step","name":"刷步","enabled":true,
                 "schedule":{"times":["08:30"],"weekdays":[0],"jitter_mins":5},
                 "kind":"zepp-step","min_step":1,"max_step":2,"verify":true}]}"#,
        );
        assert!(c.site_connections.is_empty(), "旧配置没有站点授权");
        assert_eq!(c.tasks.len(), 1);
        assert_eq!(c.tasks[0].spec.step_range(), Some((1, 2, true)));
        assert!(c.tasks[0].spec.needs_zepp_account());
    }

    /// 只有站点账号、没有 Zepp 账号：签到任务照样合法且不依赖刷步账号。
    #[test]
    fn checkin_task_does_not_require_zepp_account() {
        assert!(!checkin_task("t", "c").spec.needs_zepp_account());
        assert!(TaskConfig::default_zepp_step().spec.needs_zepp_account());
    }

    #[test]
    fn sanitize_trims_checkin_refs_and_rejects_blank_ones() {
        let mut c = AppConfig::default();
        c.tasks
            .push(checkin_task("  agentrouter.daily-login ", " conn-1 "));
        sanitize(&mut c).unwrap();
        assert_eq!(
            c.tasks[1].spec.checkin_ref(),
            Some(("agentrouter.daily-login", "conn-1"))
        );

        // 引用可以悬空（解绑之后），但不能是空的
        let mut c = AppConfig::default();
        c.tasks.push(checkin_task("agentrouter.daily-login", "  "));
        assert!(sanitize(&mut c).is_err(), "空的授权引用应报错");
    }

    #[test]
    fn sanitize_dedups_connections_by_id() {
        let mut c = AppConfig::default();
        let conn = SiteConnection {
            id: "conn-1".into(),
            template: "t".into(),
            login_method: "github".into(),
            account_id: "1".into(),
            account_label: "***".into(),
            auth_state: AUTH_OK.into(),
            user_agent: String::new(),
            ua_ch: None,
            bound_at: 0,
            paused_tasks: Vec::new(),
        };
        c.site_connections = vec![
            conn.clone(),
            conn.clone(),
            SiteConnection {
                id: "  ".into(),
                ..conn.clone()
            },
        ];
        sanitize(&mut c).unwrap();
        assert_eq!(c.site_connections.len(), 1);
        assert!(!conn.needs_auth());
        assert!(
            SiteConnection {
                auth_state: AUTH_NEEDS_REAUTH.into(),
                ..conn
            }
            .needs_auth()
        );
    }
}
