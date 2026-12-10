//! 应用配置：账号列表、步数区间、执行时间点、间隔。
//! 落盘为加密 JSON（config.dat）；密码不明文。

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

use crate::store;

/// 单个执行写入的步数上限：超过这个值没有现实意义，也容易触发云端异常。
pub const MAX_STEP_LIMIT: u32 = 100_000;
/// 账号间隔上限（秒）：避免误填把一次执行拖成几小时。
pub const MAX_GAP_SECS: u64 = 3_600;
/// 时间抖动上限（分钟）：再大就会和下一个执行点重叠，失去"准点"意义。
pub const MAX_JITTER_MINS: u32 = 30;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub user: String,
    pub password: String,
    /// 是否启用该账号
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub accounts: Vec<Account>,
    #[serde(default = "default_min")]
    pub min_step: u32,
    #[serde(default = "default_max")]
    pub max_step: u32,
    /// 北京时间执行点，如 ["08:30","12:39","22:49"]
    #[serde(default = "default_times")]
    pub run_times: Vec<String>,
    /// 多账号之间的登录间隔秒数，降低 429 概率
    #[serde(default = "default_gap")]
    pub sleep_gap_secs: u64,
    /// 是否写入云端后回读校验
    #[serde(default = "default_true")]
    pub verify: bool,
    /// 开机自启。由软件维护（每次启动按此值写/清注册表），
    /// 不直接读注册表是因为 exe 路径会随 debug→release 变化，需要能自愈。
    #[serde(default = "default_true")]
    pub autostart: bool,
    /// 定时触发的随机延迟上限（分钟）。只往后抖，不会提前触发，0 = 准点。
    #[serde(default = "default_jitter")]
    pub jitter_mins: u32,
    /// 允许自动执行的星期（0=周日 … 6=周六）。空或含越界值由 sanitize 兜底。
    #[serde(default = "default_weekdays")]
    pub weekdays: Vec<u32>,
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
            accounts: Vec::new(),
            min_step: default_min(),
            max_step: default_max(),
            run_times: default_times(),
            sleep_gap_secs: default_gap(),
            verify: true,
            autostart: true,
            jitter_mins: default_jitter(),
            weekdays: default_weekdays(),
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
    let parsed = store::decrypt(&text)
        .ok()
        .and_then(|plain| serde_json::from_slice::<AppConfig>(&plain).ok());
    match parsed {
        Some(cfg) => cfg,
        None => {
            quarantine(&path, "config");
            AppConfig::default()
        }
    }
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

/// 保存前规范化：区间顺序、数值范围、时间点格式、账号去重。
/// 校验失败返回面向用户的错误文案。
pub fn sanitize(cfg: &mut AppConfig) -> Result<(), String> {
    if cfg.min_step > cfg.max_step {
        std::mem::swap(&mut cfg.min_step, &mut cfg.max_step);
    }
    cfg.min_step = cfg.min_step.min(MAX_STEP_LIMIT);
    cfg.max_step = cfg.max_step.min(MAX_STEP_LIMIT);
    cfg.sleep_gap_secs = cfg.sleep_gap_secs.min(MAX_GAP_SECS);
    cfg.jitter_mins = cfg.jitter_mins.min(MAX_JITTER_MINS);
    // 越界星期直接剔除；全被剔光时退回"每天"，否则会永久不执行且看不出原因
    cfg.weekdays.retain(|d| *d <= 6);
    cfg.weekdays.sort_unstable();
    cfg.weekdays.dedup();
    if cfg.weekdays.is_empty() {
        cfg.weekdays = default_weekdays();
    }

    let before = cfg.run_times.len();
    cfg.run_times
        .retain(|t| crate::scheduler::parse_hhmm(t).is_some());
    if before > 0 && cfg.run_times.is_empty() {
        return Err("执行时间格式不正确，请用 HH:MM，例如 08:30".into());
    }
    cfg.run_times.sort();
    cfg.run_times.dedup();

    let mut seen = std::collections::HashSet::new();
    for a in &mut cfg.accounts {
        a.user = crate::zepp::auth::normalize_user(&a.user);
    }
    cfg.accounts.retain(|a| seen.insert(a.user.clone()));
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

    #[test]
    fn defaults_are_reasonable() {
        let c = AppConfig::default();
        assert_eq!(c.run_times.len(), 3);
        assert_eq!(c.min_step, 18000);
        assert!(c.verify);
    }

    #[test]
    fn mask_user_handles_non_ascii_without_panic() {
        // 历史上按字节切片，中文账号会落在字符中间直接 panic
        assert_eq!(mask_user("张三丰"), "***");
        assert_eq!(mask_user("测试账号甲乙"), "测试账***账号甲乙");
        assert_eq!(mask_user("1914520160@qq.com"), "191***.com");
    }

    #[test]
    fn sanitize_swaps_reversed_range_and_clamps() {
        let mut c = AppConfig {
            min_step: 30_000,
            max_step: 25_000,
            sleep_gap_secs: 99_999,
            ..Default::default()
        };
        sanitize(&mut c).unwrap();
        assert!(c.min_step <= c.max_step, "反向区间应被纠正");
        assert_eq!((c.min_step, c.max_step), (25_000, 30_000));
        assert_eq!(c.sleep_gap_secs, MAX_GAP_SECS);
    }

    #[test]
    fn sanitize_rejects_all_invalid_times() {
        let mut c = AppConfig {
            run_times: vec!["abc".into(), "25:00".into()],
            ..Default::default()
        };
        assert!(sanitize(&mut c).is_err(), "全非法时间应报错而不是静默清空");
    }

    #[test]
    fn sanitize_drops_only_invalid_times_and_dedups_accounts() {
        let mut c = AppConfig {
            run_times: vec!["08:30".into(), "abc".into(), "08:30".into()],
            accounts: vec![
                Account { user: "13800138000".into(), password: "a".into(), enabled: true },
                Account { user: "+8613800138000".into(), password: "b".into(), enabled: true },
            ],
            ..Default::default()
        };
        sanitize(&mut c).unwrap();
        assert_eq!(c.run_times, vec!["08:30".to_string()]);
        assert_eq!(c.accounts.len(), 1, "同一手机号的不同写法应去重");
        assert_eq!(c.accounts[0].user, "+8613800138000");
    }

    #[test]
    fn merge_missing_passwords_keeps_saved_secret() {
        // get_config 不再下发密码，前端回传的 password 恒为空。
        // 如果没有补回逻辑，改一次步数就会把密码抹成空，token 失效后无法自动重登。
        let source = AppConfig {
            accounts: vec![
                Account { user: "1914520160@qq.com".into(), password: "saved-pwd".into(), enabled: true },
                Account { user: "+8613800138000".into(), password: "other-pwd".into(), enabled: true },
            ],
            ..Default::default()
        };
        let mut target = AppConfig {
            accounts: vec![
                Account { user: "1914520160@qq.com".into(), password: String::new(), enabled: true },
                Account { user: "+8613800138000".into(), password: "user-typed-new".into(), enabled: true },
            ],
            ..Default::default()
        };

        merge_missing_passwords(&mut target, &source);

        assert_eq!(target.accounts[0].password, "saved-pwd", "空密码应补回磁盘上的旧值");
        assert_eq!(target.accounts[1].password, "user-typed-new", "用户新输入的密码不能被覆盖");
    }

    #[test]
    fn merge_missing_passwords_ignores_unknown_account() {
        let source = AppConfig { accounts: vec![], ..Default::default() };
        let mut target = AppConfig {
            accounts: vec![Account { user: "new@x.com".into(), password: String::new(), enabled: true }],
            ..Default::default()
        };
        merge_missing_passwords(&mut target, &source);
        assert_eq!(target.accounts[0].password, "", "新账号没有旧值可补，保持空");
    }

    #[test]
    fn sanitize_clamps_jitter_and_falls_back_to_all_weekdays() {
        // 抖动超过上限会越过下一个执行点；星期全非法会让调度永久不触发，
        // 两者都必须在保存这一层被挡住，不能指望前端。
        let mut c = AppConfig {
            jitter_mins: 9_999,
            weekdays: vec![9, 42],
            ..Default::default()
        };
        sanitize(&mut c).unwrap();
        assert_eq!(c.jitter_mins, MAX_JITTER_MINS);
        assert_eq!(c.weekdays, vec![0, 1, 2, 3, 4, 5, 6], "非法星期应退回每天");
    }

    #[test]
    fn sanitize_dedups_weekdays() {
        let mut c = AppConfig {
            weekdays: vec![5, 1, 5, 3],
            ..Default::default()
        };
        sanitize(&mut c).unwrap();
        assert_eq!(c.weekdays, vec![1, 3, 5]);
    }

    #[test]
    fn old_config_without_new_fields_gets_defaults() {
        // 升级前落盘的配置没有 autostart/jitter_mins/weekdays，
        // 缺 serde default 会导致整份配置解析失败并被隔离成 .corrupt，账号全丢。
        let json = br#"{"accounts":[{"user":"a@b.c","password":"p"}],
            "min_step":18000,"max_step":25000,"run_times":["08:30"],
            "sleep_gap_secs":15,"verify":true}"#;
        let c: AppConfig = serde_json::from_slice(json).expect("旧配置必须能解析");
        assert!(c.autostart, "老配置默认开启自启");
        assert_eq!(c.jitter_mins, 10);
        assert_eq!(c.weekdays.len(), 7);
        assert_eq!(c.accounts.len(), 1, "账号不能因为新增字段而丢失");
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
            .any(|e| e.file_name().to_string_lossy().starts_with("config.corrupt-"));
        assert!(kept, "应留下 config.corrupt-* 留档");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
