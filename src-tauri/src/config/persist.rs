use super::*;

/// 保存前的检查：由云端执行的任务此刻都还满足上云条件（[`AppConfig::cloud_blocker`]）。
///
/// 加账号、换模板都可能让一个已经上云的任务不再满足条件。这时拒绝这次修改并说清楚
/// 怎么办，而不是让「云端在跑、本地不跑」的任务悄悄变成两边都不跑。
pub fn check_cloud(cfg: &AppConfig) -> Result<(), String> {
    for t in cfg.tasks.iter().filter(|t| t.cloud) {
        if let Some(reason) = cfg.cloud_blocker(t) {
            return Err(format!(
                "{reason}。「{}」正由云端执行，请先关闭它的云端执行，再做这项修改",
                t.name
            ));
        }
    }
    Ok(())
}

pub fn data_file(data_dir: &Path) -> PathBuf {
    data_dir.join("config.dat")
}

/// 读配置文件被占用时重试几次、每次隔多久。
pub(super) const READ_ATTEMPTS: u32 = 5;

pub(super) const READ_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(100);

pub(super) fn writes_blocked(path: &Path) -> bool {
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
pub(super) fn readonly_reason(data_dir: &Path) -> Option<anyhow::Error> {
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
pub(super) fn decode(raw: &[u8]) -> Option<AppConfig> {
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
pub(super) enum ReadOutcome {
    Found(Vec<u8>),
    Missing,
    Unavailable(String),
}

/// 被占用常常是瞬时的（杀毒软件正在扫描、同步工具正在读）。稍等重试几次，
/// 仍然读不出来才当成真的读不了。
pub(super) fn read_config(path: &Path) -> ReadOutcome {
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
pub(super) fn has_no_user_data(cfg: &AppConfig) -> bool {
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
pub(super) fn reclaim_misjudged(data_dir: &Path, live: &AppConfig) -> Option<(PathBuf, AppConfig)> {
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
pub(super) fn migrate_legacy(val: &mut serde_json::Value) {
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
        cloud: false,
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

pub(super) fn take_str_list(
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

pub(super) fn take_u32_list(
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

pub(super) fn take_u32(
    obj: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Option<u32> {
    let v = obj.remove(key)?;
    v.as_u64().map(|n| n as u32)
}

/// 把无法解析的文件改名留档（保留原始密文，便于人工恢复）。返回留档路径。
pub(super) fn quarantine(path: &std::path::Path, prefix: &str) -> Option<PathBuf> {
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
