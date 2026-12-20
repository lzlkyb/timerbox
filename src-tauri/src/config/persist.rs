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
    /// 配置里有已下线站点（简直了 / SeekAI）留下的任务或授权，已从配置里清理掉。
    Retired { tasks: usize, connections: usize },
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
            Self::Retired { tasks, connections } => format!(
                "已移除不再支持的站点（简直了 / SeekAI）相关的 {tasks} 个任务与 {connections} 条站点授权；\
                 这些站点长期无法访问，不再提供支持"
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
    let mut retired: (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    // 原始配置（密文）留一份引用：清理已下线站点前要备份，方便用户事后找回
    let mut original: Option<Vec<u8>> = None;
    let live = match read_config(&path) {
        ReadOutcome::Found(raw) => {
            original = Some(raw.clone());
            retired = retired_from_raw(&raw);
            match decode_migrated(&raw) {
                Some((cfg, migrated)) => {
                    if !migrated {
                        cfg
                    } else if writes_blocked(&path) {
                        // 只读模式下没法落盘：同样不采用会重生成 ID 的迁移结果
                        decode_unmigrated(&raw).unwrap_or(cfg)
                    } else {
                        // 迁移结果（账号稳定 ID、拆分出的任务）必须立刻落盘：
                        // 否则每次启动都会重新生成 ID，云端凭据跟着对不上。
                        match save(data_dir, &cfg) {
                            Ok(()) => cfg,
                            Err(e) => {
                                log::warn!("配置迁移结果没能保存，本次不采用迁移结果: {e}");
                                // 写盘失败时不采用迁移结果（v2 配置本身能按默认值读出来），
                                // 避免运行中用的 ID 与磁盘上不一致。v1 没有任务列表，
                                // 回退等于丢掉全部任务，那种情况仍保留内存里的迁移结果。
                                decode_unmigrated(&raw).unwrap_or(cfg)
                            }
                        }
                    }
                }
                None => {
                    notes.extend(quarantine(&path, "config").map(LoadNote::Corrupt));
                    retired = (Vec::new(), Vec::new());
                    AppConfig::default()
                }
            }
        }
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
    // 配置里的已下线站点条目已经清掉并（若改过）落盘；顺手删掉它们留在本机的
    // 凭据文件与浏览器配置目录。失败只记日志，不影响这次加载。
    if (!retired.0.is_empty() || !retired.1.is_empty()) && !writes_blocked(&path) {
        // 清理不可恢复：先把清理前的原配置（仍是密文）另存一份，用户想找回时还能还原
        if let Some(raw) = original.as_deref() {
            backup_before_retire(data_dir, raw);
        }
        purge_retired_sites(data_dir, &retired.0, &retired.1);
        notes.push(LoadNote::Retired {
            tasks: retired.0.len(),
            connections: retired.1.len(),
        });
    }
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
    decode_migrated(raw).map(|(cfg, _)| cfg)
}

/// 与 [`decode`] 相同，另外告诉调用方这次是否发生了格式迁移（需要立即落盘）。
pub(super) fn decode_migrated(raw: &[u8]) -> Option<(AppConfig, bool)> {
    let text = String::from_utf8_lossy(raw);
    store::decrypt(&text).ok().and_then(|plain| {
        let mut val: serde_json::Value = serde_json::from_slice(&plain).ok()?;
        migrate_legacy(&mut val);
        let migrated = migrate_v3(&mut val);
        let retired = migrate_retired_sites(&mut val);
        let cfg = serde_json::from_value::<AppConfig>(val).ok()?;
        // v2 在迁移链上也会被顺手写回 schema=3，但只要没改内容就不必写盘
        let changed = migrated || retired || cfg.schema != original_schema(&plain);
        Some((cfg, changed))
    })
}

/// 清理已下线站点前把原始配置（密文）备份到 `config.pre-retired.bak`。
/// 已有备份时不覆盖：清理只发生一次，重复启动不会把最早那份原始配置冲掉。
fn backup_before_retire(data_dir: &Path, raw: &[u8]) {
    let backup = data_dir.join("config.pre-retired.bak");
    if backup.exists() {
        return;
    }
    if let Err(e) = crate::atomic::write(&backup, raw) {
        log::warn!("清理已下线站点前备份配置失败: {e}");
    }
}

/// 从加密配置原文里读出已下线站点引用的任务 id 与授权 id。
/// 配置解不开（或本来就没有）时返回空：那种情况本来也不会做清理。
fn retired_from_raw(raw: &[u8]) -> (Vec<String>, Vec<String>) {
    let text = String::from_utf8_lossy(raw);
    store::decrypt(&text)
        .ok()
        .and_then(|plain| serde_json::from_slice::<serde_json::Value>(&plain).ok())
        .map(|val| retired_refs(&val))
        .unwrap_or_default()
}

fn original_schema(plain: &[u8]) -> u32 {
    serde_json::from_slice::<serde_json::Value>(plain)
        .ok()
        .and_then(|v| v.get("schema").and_then(|s| s.as_u64()))
        .unwrap_or(0) as u32
}

/// 只解 v2 配置本身（不迁移）。写盘失败时退回它，避免采用无法落盘的稳定 ID。
/// v1 没有任务列表，回退会丢任务，所以只接受 schema == 2。
fn decode_unmigrated(raw: &[u8]) -> Option<AppConfig> {
    let text = String::from_utf8_lossy(raw);
    let plain = store::decrypt(&text).ok()?;
    let val: serde_json::Value = serde_json::from_slice(&plain).ok()?;
    if val.get("schema").and_then(|s| s.as_u64()) != Some(2) {
        return None;
    }
    serde_json::from_value::<AppConfig>(val).ok()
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

/// 已下线的签到站点及其在旧配置里留下的引用形式：
/// 后台签到 `kind=daily-checkin` + `site`、人工提醒 `kind=manual-checkin` + `site`、
/// 站点签到 `kind=site-checkin` + `template`，以及站点授权 `site_connections.template`。
///
/// 2026-12-19 下线「简直了」「SeekAI」：站点不可达，用户确认移除，证据与重新接入
/// 的前置条件见 `docs/已下线站点.md`。枚举变体删掉后旧配置里的 `"site":"jianzhile"`
/// 会让整份配置反序列化失败（被当成损坏留档、回退默认配置），所以必须在解析前清掉。
const RETIRED_DAILY_SITES: &[&str] = &["jianzhile"];
const RETIRED_REMINDER_SITES: &[&str] = &["jianzhile", "seekai"];
const RETIRED_TEMPLATES: &[&str] = &["jianzhile.assisted", "seekai.daily-checkin"];

/// 旧配置 JSON 里命中「已下线站点」的任务 id 与站点授权 id。
/// 授权按模板判，任务按类型+站点（或引用到已删授权）判。
fn retired_refs(val: &serde_json::Value) -> (Vec<String>, Vec<String>) {
    let mut conns = Vec::new();
    let mut retired_conns: HashSet<String> = HashSet::new();
    if let Some(list) = val.get("site_connections").and_then(|v| v.as_array()) {
        for c in list {
            let template = c
                .get("template")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            if RETIRED_TEMPLATES.contains(&template)
                && let Some(id) = c.get("id").and_then(|v| v.as_str())
            {
                retired_conns.insert(id.to_string());
                conns.push(id.to_string());
            }
        }
    }
    let mut tasks = Vec::new();
    if let Some(list) = val.get("tasks").and_then(|v| v.as_array()) {
        for t in list {
            let kind = t.get("kind").and_then(|v| v.as_str()).unwrap_or_default();
            let site = t.get("site").and_then(|v| v.as_str()).unwrap_or_default();
            let template = t
                .get("template")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let connection = t
                .get("connection")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let retired = match kind {
                "daily-checkin" => RETIRED_DAILY_SITES.contains(&site),
                "manual-checkin" => RETIRED_REMINDER_SITES.contains(&site),
                // 授权没了，这条任务已经无处可跑
                "site-checkin" => {
                    RETIRED_TEMPLATES.contains(&template)
                        || (!connection.is_empty() && retired_conns.contains(connection))
                }
                _ => false,
            };
            if retired && let Some(id) = t.get("id").and_then(|v| v.as_str()) {
                tasks.push(id.to_string());
            }
        }
    }
    (tasks, conns)
}

/// 清掉旧配置里指向已下线站点的任务、授权与关联记录（`handoffs` / `daily_bindings`）。
/// 返回是否改动过：改了就立即落盘（清理是一次性的，不落盘下次启动还得再清）。
/// 只按内容判断、不依赖 schema 版本，可以安全地每轮启动重复执行。
pub(super) fn migrate_retired_sites(val: &mut serde_json::Value) -> bool {
    let (tasks, conns) = retired_refs(val);
    if tasks.is_empty() && conns.is_empty() {
        return false;
    }
    let Some(obj) = val.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    for key in ["site_connections", "tasks"] {
        if let Some(list) = obj.get_mut(key).and_then(|v| v.as_array_mut()) {
            let ids: HashSet<&str> = if key == "tasks" {
                tasks.iter().map(String::as_str).collect()
            } else {
                conns.iter().map(String::as_str).collect()
            };
            let before = list.len();
            list.retain(|t| {
                t.get("id")
                    .and_then(|v| v.as_str())
                    .is_none_or(|id| !ids.contains(id))
            });
            changed |= list.len() != before;
        }
    }
    for key in ["handoffs", "daily_bindings"] {
        if let Some(map) = obj.get_mut(key).and_then(|v| v.as_object_mut()) {
            for id in &tasks {
                changed |= map.remove(id).is_some();
            }
        }
    }
    changed
}

/// 删除已下线站点任务留在本机的东西：后台签到凭据（`daily-credentials.dat`）、
/// 当日签到标记文件，以及站点授权的浏览器配置目录（含其中的站点会话）。
///
/// 迁移本身只改配置 JSON，不碰磁盘；这里收拾迁移留下的本机文件。删除失败只记日志：
/// 残留的加密凭据不会再被任何任务读到，浏览器目录下次清理还会再试。
pub fn purge_retired_sites(data_dir: &Path, task_ids: &[String], conn_ids: &[String]) {
    for id in task_ids {
        if let Err(e) = crate::daily_store::delete(data_dir, id) {
            log::warn!("清理已下线站点的本机凭据失败（{id}）: {e}");
        }
        let _ = fs::remove_file(crate::commands::daily_marker(data_dir, id));
    }
    for id in conn_ids {
        if let Err(e) = crate::checkin::browser::remove_profile(data_dir, id) {
            log::warn!("清理已下线站点的浏览器配置失败（{id}）: {e}");
        }
    }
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
    if schema >= 2 {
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
            account_id: String::new(),
            step: crate::zepp::strategy::StepSettings {
                min_step,
                max_step,
                verify,
                auto_bind: true,
                ..Default::default()
            },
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
    obj.insert("schema".into(), serde_json::json!(2));
}

/// v2 → v3：账号补稳定 ID；旧刷步任务绑定账号（多个启用账号时按账号拆成多条任务）。
///
/// 只在 `schema < 3` 时执行一次。拆分结果必须马上落盘（见 `load_reported`），
/// 否则每次启动都会重新生成 ID。
pub(super) fn migrate_v3(val: &mut serde_json::Value) -> bool {
    let Some(obj) = val.as_object_mut() else {
        return false;
    };
    let schema = obj.get("schema").and_then(|v| v.as_u64()).unwrap_or(0);
    if schema >= u64::from(SCHEMA_VERSION) {
        return false;
    }
    let mut seen: HashSet<String> = HashSet::new();
    if let Some(accounts) = obj.get_mut("accounts").and_then(|v| v.as_array_mut()) {
        for account in accounts.iter_mut() {
            let Some(a) = account.as_object_mut() else {
                continue;
            };
            let existing = a
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .trim()
                .to_string();
            let id = if !existing.is_empty() && seen.insert(existing.clone()) {
                existing
            } else {
                fresh_account_id(&mut seen)
            };
            a.insert("id".into(), serde_json::Value::String(id));
        }
    }
    let enabled: Vec<(String, String)> = obj
        .get("accounts")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|a| a.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true))
                .filter_map(|a| {
                    let id = a.get("id").and_then(|v| v.as_str())?.to_string();
                    let user = a
                        .get("user")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    Some((id, user))
                })
                .collect()
        })
        .unwrap_or_default();
    let mut demoted: Vec<String> = Vec::new();
    if let Some(tasks) = obj.get_mut("tasks").and_then(|v| v.as_array_mut()) {
        let mut used_ids: HashSet<String> = tasks
            .iter()
            .filter_map(|t| t.get("id").and_then(|v| v.as_str()).map(str::to_string))
            .collect();
        let mut extra = Vec::new();
        for task in tasks.iter_mut() {
            if task.get("kind").and_then(|v| v.as_str()) != Some("zepp-step") {
                continue;
            }
            let Some(t) = task.as_object_mut() else {
                continue;
            };
            if t.get("account_id")
                .and_then(|v| v.as_str())
                .is_some_and(|s| !s.trim().is_empty())
            {
                continue;
            }
            match enabled.as_slice() {
                [] => {
                    t.insert(
                        "account_id".into(),
                        serde_json::Value::String(String::new()),
                    );
                }
                [(id, _)] => {
                    t.insert("account_id".into(), serde_json::Value::String(id.clone()));
                }
                many => {
                    let base = t
                        .get("name")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("刷步")
                        .to_string();
                    let named = |user: &str| zepp_split_name(&base, user);
                    t.insert(
                        "account_id".into(),
                        serde_json::Value::String(many[0].0.clone()),
                    );
                    t.insert("name".into(), serde_json::Value::String(named(&many[0].1)));
                    for (id, user) in &many[1..] {
                        let mut copy = t.clone();
                        let new_id = loop {
                            let candidate = format!("zepp-step-{}", uuid::Uuid::new_v4().simple());
                            if used_ids.insert(candidate.clone()) {
                                break candidate;
                            }
                        };
                        copy.insert("id".into(), serde_json::Value::String(new_id));
                        copy.insert("account_id".into(), serde_json::Value::String(id.clone()));
                        copy.insert("name".into(), serde_json::Value::String(named(user)));
                        extra.push(serde_json::Value::Object(copy));
                    }
                }
            }
        }
        tasks.extend(extra);

        // v2 允许同一账号下开着多条云端刷步任务（共用同一份 default 凭据）；
        // v3 云端凭据按账号主体存，一条账号只能对应一份凭据（含步数区间与回读开关）。
        // 保留第一条云端任务，其余退回本机执行，否则迁移出的配置连保存校验都过不了。
        let mut cloud_accounts: HashSet<String> = HashSet::new();
        for task in tasks.iter_mut() {
            let Some(t) = task.as_object_mut() else {
                continue;
            };
            if t.get("kind").and_then(|v| v.as_str()) != Some("zepp-step")
                || t.get("cloud").and_then(|v| v.as_bool()) != Some(true)
            {
                continue;
            }
            let account = t
                .get("account_id")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .trim()
                .to_string();
            if account.is_empty() || !cloud_accounts.insert(account) {
                t.insert("cloud".into(), serde_json::Value::Bool(false));
                if let Some(id) = t.get("id").and_then(|v| v.as_str()) {
                    demoted.push(id.to_string());
                }
            }
        }
    }
    if !demoted.is_empty()
        && let Some(handoffs) = obj.get_mut("handoffs").and_then(|v| v.as_object_mut())
    {
        for id in demoted {
            handoffs.remove(&id);
        }
    }
    obj.insert("schema".into(), serde_json::json!(SCHEMA_VERSION));
    true
}

fn fresh_account_id(seen: &mut HashSet<String>) -> String {
    loop {
        let id = new_account_id();
        if seen.insert(id.clone()) {
            return id;
        }
    }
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
