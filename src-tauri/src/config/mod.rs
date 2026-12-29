//! 应用配置：账号列表、任务列表（每个任务自带时间表与参数）、全局间隔与自启。
//! 落盘为加密 JSON（config.dat）；密码不明文。
//!
//! 从 v1（只有刷步、时间表在顶层）升级到 v2（多任务）时，旧字段不会直接丢弃：
//! `load()` 里通过 [`migrate_legacy`] 把顶层 `run_times/weekdays/jitter_mins/...`
//! 合成为一条 `zepp-step` 任务。是否迁移由 `schema` 版本号判定，
//! 不能靠「tasks 是否为空」——用户可能主动删光任务，那样会被误判成旧配置而复活一条。

use crate::store;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

mod window;

pub use window::*;

mod persist;

mod rules;

pub use persist::*;
pub use rules::*;

/// 当前配置格式版本。v1 没有这个字段（缺省 0）。
/// v2：多任务与任务级时间表。v3：刷步任务绑定账号（账号有稳定 ID）。
pub const SCHEMA_VERSION: u32 = 3;

/// 账号的稳定标识：任务绑定与云端凭据主体都用它，不拿手机号/邮箱当标识。
pub fn new_account_id() -> String {
    format!("acc-{}", uuid::Uuid::new_v4().simple())
}

/// 单个执行写入的步数上限：超过这个值没有现实意义，也容易触发云端异常。
pub const MAX_STEP_LIMIT: u32 = 100_000;

/// 账号间隔上限（秒）：避免误填把一次执行拖成几小时。
pub const MAX_GAP_SECS: u64 = 3_600;

/// 时间抖动上限（分钟）：再大就会和下一个执行点重叠，失去"准点"意义。
/// 与云端 planner 的 `.min(120)` 和前端 `JITTER_LIMIT` 保持一致。
pub const MAX_JITTER_MINS: u32 = 120;

/// 刷步任务的固定 id：旧版配置迁移后用它，marker 的旧格式也归到它名下。
pub const ZEPP_STEP_ID: &str = "zepp-step";

/// 站点签到任务的类型 ID。新任务追加 UUID，旧任务沿用已有标识。
pub const SITE_CHECKIN_ID: &str = "site-checkin";

pub const MANUAL_CHECKIN_ID: &str = "manual-checkin";

/// 站点授权的引用记录。**不含任何凭据**：续登用的会话在隔离的浏览器配置目录里
/// （见 `checkin::browser`），这里只记「哪个模板、哪个账号、哪种登录方式」。
/// 任务、日志、登记都只引用 `id`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteConnection {
    pub id: String,
    /// 模板 id
    pub template: String,
    /// 绑定时选定的站点入口：模板声明的等价域名之一（主入口或备用域名）。
    /// 留空表示主入口。会话是按域名存的，换入口等于重新绑定。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub origin: String,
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
    #[serde(default)]
    pub verification: crate::checkin::acceptance::Verification,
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
    /// 稳定标识（`acc-<uuid>`）。旧配置在 v3 迁移时补齐，之后改账号、密码、启停都不变。
    #[serde(default)]
    pub id: String,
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
    /// 刷步：往 Zepp Life 写当日步数（一条任务只操作绑定的那一个账号）。
    ///
    /// 步数设置整体收在 `step`（[`crate::zepp::strategy::StepSettings`]）里，
    /// 用 `#[serde(flatten)]` 平铺回任务 JSON：旧配置的 `min_step/max_step/verify/auto_bind`
    /// 原样兼容，新字段全部 `#[serde(default)]`，缺省即旧行为。
    ZeppStep {
        /// 绑定的账号 ID；空串表示未绑定（旧配置迁移后没有可用账号时的状态）
        #[serde(default)]
        account_id: String,
        #[serde(flatten)]
        step: crate::zepp::strategy::StepSettings,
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
    DailyCheckin {
        site: crate::daily::Site,
    },
    /// 社区站点手动签到提醒。只存预置站点 id 和用户自行确认日期。
    ManualCheckin {
        site: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        confirmed_day: Option<String>,
    },
}

/// 刷步任务的完整步数设置（区间、模式、折算、上限、回读、设备等）。
///
/// 云端刷步的凭据里带着这一组值（见 `cloud::creds::zepp_payload`），所以保存配置时
/// 要比较它改没改，改了就得把新的那份重新传给云端。与 `runner::StepParams`（一次执行
/// 实际写入的参数）不是一回事。
pub use crate::zepp::strategy::StepSettings;

impl TaskSpec {
    /// 面向用户的类型名，用于日志/任务列表展示。
    pub fn label(&self) -> &'static str {
        match self {
            Self::ZeppStep { .. } => "刷步",
            Self::SiteCheckin { .. } => "签到",
            Self::DailyCheckin { site } => site.label(),
            Self::ManualCheckin { .. } => "签到提醒",
        }
    }

    pub fn kind_id(&self) -> &'static str {
        match self {
            Self::ZeppStep { .. } => ZEPP_STEP_ID,
            Self::SiteCheckin { .. } => SITE_CHECKIN_ID,
            Self::DailyCheckin { .. } => "daily-checkin",
            Self::ManualCheckin { .. } => MANUAL_CHECKIN_ID,
        }
    }

    /// 步数设置（仅刷步任务有意义）。
    pub fn step_settings(&self) -> Option<StepSettings> {
        match self {
            Self::ZeppStep { step, .. } => Some(step.clone()),
            Self::SiteCheckin { .. } | Self::DailyCheckin { .. } | Self::ManualCheckin { .. } => {
                None
            }
        }
    }

    /// 站点签到的（模板 id, 授权引用）；其它类型返回 None。
    pub fn checkin_ref(&self) -> Option<(&str, &str)> {
        match self {
            Self::SiteCheckin {
                template,
                connection,
            } => Some((template, connection)),
            Self::ZeppStep { .. } | Self::DailyCheckin { .. } | Self::ManualCheckin { .. } => None,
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
    /// 由云端执行：这台电脑不再跑它，只把计划同步给云端，由云端按计划代为执行。
    ///
    /// 任务本身仍是启用的。它只经 `cloud::creds::enable` 置位 —— 那条路径先上传凭据、
    /// 上传成功才改这一位；通用的保存配置不采纳界面回传的值（见 `save_config`）。
    #[serde(default)]
    pub cloud: bool,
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
            cloud: false,
            schedule: Schedule::default(),
            spec: TaskSpec::ZeppStep {
                account_id: String::new(),
                step: StepSettings::default(),
            },
        }
    }
}

/// 站点模板能否不靠浏览器、只靠接口完成签到并确认结果。
///
/// 云端没有浏览器：只有「独立签到接口 + 状态回查」的站点（New API 一族，
/// [`crate::checkin::template::Action::Click`]）能由云端执行。靠「退出后重新登录即签到」
/// 的站点（[`crate::checkin::template::Action::Relogin`]，如 AgentRouter）要走浏览器里的
/// 授权流程，云端做不了。状态接口为空时同样不行 —— 云端无从确认这一天的结果。
pub fn template_cloud_capable(tpl: &crate::checkin::template::SiteTemplate) -> bool {
    use crate::checkin::template::Action;
    matches!(&tpl.action, Action::Click { status, .. } if !status.api.trim().is_empty())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Handoff {
    pub id: String,
    pub version: i64,
    pub cloud: bool,
    pub pending: bool,
    pub last: crate::marker::Marker,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim_day: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub handoffs: std::collections::BTreeMap<String, Handoff>,
    /// 本地绑定代号只用于区分历史回执，改任务名不会换代，更新绑定时换代。
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub daily_bindings: std::collections::BTreeMap<String, String>,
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
    /// 用户添加的站点（由站点探测生成、用户确认后保存）。只加字段不升 schema
    /// 版本，理由同 `window`。每次取用都要过 `checkin::template::SiteTemplate::customized`：
    /// 配置是外部输入，其中的导航规则不被信任。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub site_templates: Vec<crate::checkin::template::SiteTemplate>,
    /// 多账号之间的登录间隔秒数，降低 429 概率（全局，因为账号是共享的）
    #[serde(default = "default_gap")]
    pub sleep_gap_secs: u64,
    /// 开机自启。由软件维护（每次启动按此值写/清注册表），
    /// 不直接读注册表是因为 exe 路径会随 debug→release 变化，需要能自愈。
    #[serde(default = "default_true")]
    pub autostart: bool,
    /// 仅控制本机任务的系统通知。旧配置沿用原先的失败提醒行为。
    #[serde(default = "default_true")]
    pub task_notifications: bool,
    /// 窗口几何记忆。
    ///
    /// 纯附加字段：旧配置没有它时 `#[serde(default)]` 给出默认值，所以**不需要**
    /// 升 `SCHEMA_VERSION` —— 而升版本会让 `migrate_legacy` 对已迁移的配置重新
    /// 走一遍 legacy 合成逻辑，凭空复活一条已删除的任务。
    #[serde(default)]
    pub window: WindowPrefs,
    /// AI 管家（盒仔玥玥）的模型设置：预设、地址、模型名、是否允许发送、超时。
    ///
    /// 同样是纯附加字段，不需要升 `SCHEMA_VERSION`。模型密钥不在这里——它只放
    /// 系统凭据库（见 `agent::settings`）。由 AI 设置命令维护，保存配置时后端
    /// 以自己手里的为准，见 `save_config_core`。
    #[serde(default)]
    pub ai: crate::agent::settings::AiSettings,
}

fn default_true() -> bool {
    true
}

#[cfg(test)]
impl AppConfig {
    pub(crate) fn with_step_fixture() -> Self {
        Self {
            tasks: vec![TaskConfig::default_zepp_step()],
            ..Self::default()
        }
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            schema: SCHEMA_VERSION,
            handoffs: Default::default(),
            daily_bindings: Default::default(),
            accounts: Vec::new(),
            tasks: Vec::new(),
            site_connections: Vec::new(),
            site_templates: Vec::new(),
            sleep_gap_secs: default_gap(),
            autostart: true,
            task_notifications: true,
            window: WindowPrefs::default(),
            ai: crate::agent::settings::AiSettings::default(),
        }
    }
}

impl AppConfig {
    /// 刷步任务绑定的账号：必须存在、启用且有密码。返回账号或给用户看的原因。
    pub fn zepp_account_of<'a>(&'a self, account_id: &str) -> Result<&'a Account, String> {
        let id = account_id.trim();
        if id.is_empty() {
            return Err("刷步任务还没有绑定账号，请先编辑任务选择账号".into());
        }
        let Some(account) = self.accounts.iter().find(|a| a.id == id) else {
            return Err("刷步任务绑定的账号已不存在，请重新编辑任务选择账号".into());
        };
        if !account.enabled {
            return Err(format!(
                "刷步任务绑定的账号 {} 已停用",
                mask_user(&account.user)
            ));
        }
        if account.password.is_empty() {
            return Err(format!(
                "刷步任务绑定的账号 {} 缺少密码",
                mask_user(&account.user)
            ));
        }
        Ok(account)
    }

    /// 这个任务此刻能不能由云端执行；不能时返回给用户看的原因。
    ///
    /// 开启云端执行（`cloud::creds::enable`）、保存配置（[`check_cloud`]）与云端快照
    /// （`cloud::sync::snapshot_json`）都只认这一处判断，规则不会各说各话：
    ///
    /// - **刷步**：任务必须绑定一个存在且启用的账号，且同一账号只能有一条云端刷步任务
    ///   （云端凭据按账号主体存，里面带着这条任务的步数区间）；
    /// - **站点签到**：只认能靠接口完成并回查的站点，见 [`template_cloud_capable`]。
    ///
    /// 不看任务是否启用、授权是否还在：关着的任务照样可以留在云端执行计划里，
    /// 已经上云的站点任务在解除授权之前也仍然有效。
    pub fn cloud_blocker(&self, task: &TaskConfig) -> Option<String> {
        match &task.spec {
            TaskSpec::ZeppStep { account_id, .. } => {
                if let Err(reason) = self.zepp_account_of(account_id) {
                    return Some(reason);
                }
                let id = account_id.trim();
                let duplicate = self.tasks.iter().any(|other| {
                    other.id != task.id
                        && other.cloud
                        && matches!(&other.spec, TaskSpec::ZeppStep { account_id: other_id, .. } if other_id.trim() == id)
                });
                duplicate.then(|| "这个账号已经有一条由云端执行的刷步任务".into())
            }
            TaskSpec::SiteCheckin { template, .. } => {
                // 用户添加的站点模板存在这份配置里，所以要从配置解析，不能只查内置列表
                let Some(tpl) = crate::checkin::template::resolve(self, template) else {
                    return Some(format!("找不到「{}」的签到模板，无法由云端执行", task.name));
                };
                if template_cloud_capable(&tpl) {
                    return None;
                }
                use crate::checkin::template::Action;
                let why = match &tpl.action {
                    Action::Click { .. } => "没有签到状态查询接口，云端无法确认结果",
                    Action::Relogin { .. } => "靠「退出后重新登录」签到，必须在浏览器里完成",
                };
                Some(format!("「{}」{why}，暂不支持由云端执行", tpl.label))
            }
            TaskSpec::DailyCheckin { .. } => None,
            TaskSpec::ManualCheckin { .. } => {
                Some("签到提醒仅在本机执行，需要你手动完成签到".into())
            }
        }
    }
}

/// 这次运行里读不出来的配置文件（按路径记，测试各用各的临时目录，互不影响）。
///
/// 读不出来却继续用默认配置运行，下一次保存就会把真实配置覆盖掉 —— 账号、任务
/// 全没。所以置位之后拒绝写入，直到重启后能正常读出。
static WRITE_BLOCKED: std::sync::LazyLock<std::sync::Mutex<HashSet<PathBuf>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(HashSet::new()));

#[cfg(test)]
mod tests;
