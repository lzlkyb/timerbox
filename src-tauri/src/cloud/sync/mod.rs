//! 快照构建与后台同步。
//!
//! 同步线程每 30 秒做三件事：
//! 1. 心跳，取走网页排下的「立即执行」命令，跑完回执；
//! 2. 配置变了就推一轮任务镜像，没变也每小时兜一次；
//! 3. 把云端执行的结果记进本地运行日志（见 [`pull_runs`]）。
//!
//! 云端不可达只影响同步状态，本地调度与执行照常。但云端**不再认这台电脑**时不一样
//! （设备在网页上被吊销）：那边的任务已经停了，这里要把它们改回本地执行并断开，
//! 见 [`on_revoked`]。

use crate::app_state::AppState;
use crate::cloud::client::{CloudClient, Command};
use crate::cloud::creds;
use crate::cloud::store::{self, CloudState};
use crate::commands::try_acquire;
use crate::config::{self, AppConfig, TaskSpec};
use crate::run_log::{self, RunRecord};
use serde_json::{Value, json};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

mod handoff;
mod pull;
use handoff::send_snapshot;

pub use pull::*;

/// 心跳周期：网页点了「立即执行」，最多等这么久。
const TICK: Duration = Duration::from_secs(30);

/// 没变化也每小时推一次，防止云端数据被误清后一直空着。
const FULL_PUSH_SECS: u64 = 3600;

/// 读不到时区名时的退路：云端自己的默认值也是它。
const FALLBACK_TIMEZONE: &str = "Asia/Shanghai";

/// 手动同步与后台同步可能同时发生，串行化，免得来回覆盖 last_sync。
static PUSH_LOCK: Mutex<Option<ConfirmedPush>> = Mutex::new(None);

struct ConfirmedPush {
    device: i64,
    origin: String,
    hash: String,
    at: std::time::Instant,
}

fn should_push(last: Option<&ConfirmedPush>, st: &CloudState, snapshot: &Value) -> bool {
    handoff::needs_retry(snapshot)
        || last.is_none_or(|p| {
            p.device != st.device_id
                || p.origin != st.server_origin()
                || p.hash != hash_json(snapshot)
                || p.at.elapsed() >= Duration::from_secs(FULL_PUSH_SECS)
        })
}

// 手动和后台推送共用最后一次确认。否则 A → 手动推送 B → A 会漏发第二次 A。
fn push_and_remember(
    last: &mut Option<ConfirmedPush>,
    st: &CloudState,
    snapshot: &Value,
    send: impl FnOnce() -> Result<usize, String>,
) -> Result<usize, String> {
    // 请求失败也可能已由服务端落库，下一轮必须重新核对。
    *last = None;
    let result = send()?;
    *last = Some(ConfirmedPush {
        device: st.device_id,
        origin: st.server_origin(),
        hash: hash_json(snapshot),
        at: std::time::Instant::now(),
    });
    Ok(result)
}

/// 复用的 HTTP 客户端：每次新建阻塞客户端都会另起一个运行时线程并重新加载 TLS，
/// 30 秒一轮重建一次不划算。连接池只有地址或令牌变了才换（被 401 拒掉的那只也换）。
struct CachedClient {
    origin: String,
    token: String,
    client: Arc<CloudClient>,
}

static CLIENT_CACHE: Mutex<Option<CachedClient>> = Mutex::new(None);

fn cached_client(origin: &str, token: &str) -> Result<Arc<CloudClient>, String> {
    let mut cache = CLIENT_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(cached) = cache.as_ref()
        && cached.origin == origin
        && cached.token == token
        && !cached.client.revoked()
    {
        return Ok(Arc::clone(&cached.client));
    }
    let client = Arc::new(CloudClient::new(origin, token)?);
    *cache = Some(CachedClient {
        origin: origin.to_string(),
        token: token.to_string(),
        client: Arc::clone(&client),
    });
    Ok(client)
}

/// 这台电脑的时区（IANA 名）。云端按它算「到点」与业务日，所以必须跟着电脑走：
/// 电脑在别的时区时，08:30 指的是那边的 08:30。读不出来退回北京时间。
fn local_timezone() -> String {
    iana_time_zone::get_timezone().unwrap_or_else(|_| FALLBACK_TIMEZONE.to_string())
}

/// 由桌面端配置生成云端快照。只含展示与调度信息：没有密码、token、Cookie。
///
/// `executor` 说的是这个任务由谁执行：开了「由云端执行」的是 `cloud`，其余是 `local`。
/// 服务器会整份拒收「由云端执行却不能上云」的任务，所以不能上云的一律按 `local` 报 ——
/// 真出现这种配置（模板换了、账号变了）时宁可让云端先不管它，也不能让一条坏数据
/// 把整份快照连同其它任务一起拖垮。站点能不能上云只认
/// [`config::template_cloud_capable`]，与开启云端执行时的检查是同一条判断。
#[cfg(test)]
fn snapshot_json(cfg: &AppConfig, cloud_tasks_only: bool) -> Value {
    snapshot_with_capability(cfg, cloud_tasks_only, false)
}

/// 生成云端快照。`zepp_accounts` 为真（云端快照协议 ≥ 3 且旧凭据已迁移）时，
/// 刷步任务才带上 `zepp_account_id`；旧云端是 `deny_unknown_fields`，多一个字段会整份拒收。
pub(crate) fn snapshot_with_capability(
    cfg: &AppConfig,
    cloud_tasks_only: bool,
    zepp_accounts: bool,
) -> Value {
    // 服务器会为缺省 updated_at 填写接收时间。快照只含业务字段，避免每次心跳都触发全量写入。
    let timezone = local_timezone();
    let tasks: Vec<Value> = cfg
        .tasks
        .iter()
        .filter(|t| !cloud_tasks_only || t.cloud)
        .filter_map(|t| {
            let (kind, template_id, connection_local_id, cloud_capable) = match &t.spec {
                // 人工提醒只在本机运行。云端不接受此类型，混入会导致整份快照被拒收。
                TaskSpec::DailyCheckin{..} if !t.cloud => return None,
                // 只同步随机绑定编号，供云端在执行时记下归属。凭据仍按任务 ID 寻址。
                TaskSpec::DailyCheckin{site} => (site.kind(), Value::Null, json!(cfg.daily_bindings.get(&t.id)), true),
                TaskSpec::ManualCheckin { .. } => return None,
                TaskSpec::ZeppStep { .. } => ("zepp-step", Value::Null, Value::Null, true),
                TaskSpec::SiteCheckin {
                    template,
                    connection,
                } => (
                    "site-checkin",
                    json!(template),
                    json!(connection),
                    // 站点签到要浏览器登录；只有靠接口就能签、能回查的站点云端才做得了
                    (t.cloud || crate::checkin::acceptance::eligible(cfg, t, false))
                        && crate::checkin::template::resolve(cfg, template)
                            .is_some_and(|tpl| config::template_cloud_capable(&tpl)),
                ),
            };
            let mut task = json!({
                "local_id": t.id,
                "kind": kind,
                "name": t.name,
                "executor": if t.cloud && cfg.handoffs.get(&t.id).is_none_or(|h| h.cloud) && cloud_capable { "cloud" } else { "local" },
                "enabled": t.enabled,
                "schedule": t.schedule,
                "template_id": template_id,
                "connection_local_id": connection_local_id,
                "cloud_capable": cloud_capable,
                "timezone": if matches!(t.spec,TaskSpec::DailyCheckin{..}) { FALLBACK_TIMEZONE } else { &timezone },
            });
            if zepp_accounts
                && let TaskSpec::ZeppStep { account_id, .. } = &t.spec
                && !account_id.trim().is_empty()
            {
                task["zepp_account_id"] = json!(account_id.trim());
            }
            Some(task)
        })
        .collect();
    let handoffs: std::collections::BTreeMap<_, _> = cfg
        .handoffs
        .iter()
        .filter(|(id, _)| {
            tasks
                .iter()
                .any(|t| t["local_id"].as_str() == Some(id.as_str()))
        })
        .collect();
    json!({ "schema": if handoffs.is_empty() {1} else {2}, "tasks": tasks, "handoffs": handoffs })
}

/// 迁移时直接推一份快照（已持有 `PUSH_LOCK` 的调用方用）。
pub(crate) fn send_snapshot_now(
    app: &AppHandle,
    client: &CloudClient,
    body: &Value,
) -> Result<usize, String> {
    send_snapshot(app, client, body)
}

/// 刷新云端快照协议能力；发现服务器升级到支持多账号的版本时执行一次旧的 `default` 凭据迁移。
/// 迁移失败记在凭据问题上，不阻塞后续快照（继续走旧的 default 路径）。
/// 调用方需已经持有 `PUSH_LOCK`。
fn refresh_capabilities_locked(app: &AppHandle, data_dir: &Path, client: &CloudClient) {
    let meta = match client.meta() {
        Ok(m) => m,
        Err(e) => {
            log::warn!("读取云端版本信息失败: {e}");
            return;
        }
    };
    let mut st = store::load(data_dir);
    if st.server_snapshot_schema != meta.snapshot_schema {
        st.server_snapshot_schema = meta.snapshot_schema;
        if let Err(e) = store::save(data_dir, &st) {
            log::warn!("保存云端协议版本失败: {e}");
        }
    }
    if meta.snapshot_schema >= 3
        && !st.zepp_accounts_migrated
        && let Err(e) = creds::migrate_zepp_accounts(app, client)
    {
        log::warn!("云端刷步账号迁移未完成，继续使用旧的默认凭据: {e}");
        store::note_cred_issue(
            data_dir,
            &format!("{}:{}", creds::KIND_ZEPP, creds::ZEPP_SUBJECT),
            &format!("云端刷步账号迁移未完成：{e}"),
        );
        let _ = app.emit("cloud-runs", ());
    }
    let st = store::load(data_dir);
    if st.zepp_default_pending_cleanup && st.zepp_accounts_migrated {
        creds::cleanup_zepp_default(client, data_dir);
    }
}

/// 供命令/凭据流程调用：自己取得 `PUSH_LOCK` 再刷新能力与迁移。
pub(crate) fn refresh_capabilities(app: &AppHandle, data_dir: &Path, client: &CloudClient) {
    let _guard = PUSH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    refresh_capabilities_locked(app, data_dir, client);
}

/// 立刻推一轮快照。失败时把原因记进 `last_error`，不弹窗、不阻塞执行。
pub fn push(app: &AppHandle) -> Result<usize, String> {
    let mut last = PUSH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let state = app.state::<AppState>();
    let data_dir = state.data_dir.clone();
    let st = store::load(&data_dir);
    if !st.paired() {
        return Err("还没有连接云端".into());
    }
    let client = cached_client(&st.server_origin(), &st.token)?;
    // 先刷新云端协议能力（必要时完成旧账号迁移），再按当前能力生成快照
    refresh_capabilities_locked(app, &data_dir, &client);
    let st = store::load(&data_dir);
    let cfg = state
        .config
        .lock()
        .map(|c| c.clone())
        .unwrap_or_else(|e| e.into_inner().clone());
    let snapshot = snapshot_with_capability(&cfg, st.cloud_tasks_only, st.supports_zepp_accounts());
    let n = match push_and_remember(&mut last, &st, &snapshot, || {
        send_snapshot(app, &client, &snapshot)
    }) {
        Ok(n) => n,
        Err(e) => {
            store::note_error(&data_dir, &e);
            let _ = app.emit("cloud-runs", ());
            return Err(e);
        }
    };
    let mut st = store::load(&data_dir);
    st.last_sync = chrono::Utc::now().timestamp();
    st.last_error.clear();
    if let Err(e) = store::save(&data_dir, &st) {
        log::warn!("保存同步状态失败: {e}");
    }
    Ok(n)
}

/// 起后台同步线程。与调度线程一样，只依赖 `AppState`，不依赖窗口。
pub fn start(app: AppHandle) {
    std::thread::spawn(move || {
        // 上一次拉云端执行结果失败的原因。同一个失败每 30 秒重来一次，只记第一次
        let mut runs_error = String::new();
        // 云端状态来自 cloud.dat：没有别处写过就不必每轮重新读盘解密
        let mut cached_state: Option<(u64, CloudState)> = None;
        // 本地最后还有没有任务在云端跑。最后一个云任务关掉后再补拉一轮，
        // 以免错过它刚切回本机时还在跑的那一次；之后不再发空请求。
        let mut had_cloud_tasks = true;
        loop {
            std::thread::sleep(TICK);
            if app.state::<AppState>().quitting.load(Ordering::SeqCst) {
                return;
            }
            let state = app.state::<AppState>();
            let data_dir = state.data_dir.clone();
            let stamp = store::generation();
            let st = match &cached_state {
                Some((seen, cached)) if *seen == stamp => cached.clone(),
                _ => {
                    let fresh = store::load(&data_dir);
                    cached_state = Some((stamp, fresh.clone()));
                    fresh
                }
            };
            if !st.paired() {
                *PUSH_LOCK.lock().unwrap_or_else(|e| e.into_inner()) = None;
                continue;
            }
            let client = match cached_client(&st.server_origin(), &st.token) {
                Ok(c) => c,
                Err(e) => {
                    store::note_error(&data_dir, &e);
                    let _ = app.emit("cloud-runs", ());
                    continue;
                }
            };

            match client.heartbeat() {
                Ok(commands) => {
                    for cmd in commands {
                        run_command(&app, &client, &cmd);
                    }
                }
                Err(e) => {
                    store::note_error(&data_dir, &e);
                    let _ = app.emit("cloud-runs", ());
                }
            }
            // 云端已经不认这台电脑：收尾之后这一轮就不用往下做了
            if client.revoked() {
                on_revoked(&app, &st.token);
                continue;
            }

            // 整份替换会删除缺失的任务，后台旧快照不能越过用户刚完成的切换。
            let mut push_guard = PUSH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            if stamp != store::generation()
                && !revocation_still_applies(&store::load(&data_dir), &st.token)
            {
                continue;
            }
            // 云端能力还没确认、旧账号还没迁移、或默认凭据待清理时刷新一次
            {
                let now = store::load(&data_dir);
                if now.server_snapshot_schema < 4
                    || !now.zepp_accounts_migrated
                    || now.zepp_default_pending_cleanup
                {
                    refresh_capabilities_locked(&app, &data_dir, &client);
                }
            }
            let (snapshot, has_cloud_tasks) = {
                let state = app.state::<AppState>();
                let cfg = state
                    .config
                    .lock()
                    .map(|c| c.clone())
                    .unwrap_or_else(|e| e.into_inner().clone());
                let caps = store::load(&data_dir);
                let snapshot = snapshot_with_capability(
                    &cfg,
                    st.cloud_tasks_only,
                    caps.supports_zepp_accounts(),
                );
                // 以快照里真正交给云端的任务为准（交接过渡期 executor 可能是 local）
                let has = snapshot["tasks"]
                    .as_array()
                    .is_some_and(|tasks| tasks.iter().any(|t| t["executor"] == "cloud"));
                (snapshot, has)
            };
            if should_push(push_guard.as_ref(), &st, &snapshot) {
                match push_and_remember(&mut push_guard, &st, &snapshot, || {
                    send_snapshot(&app, &client, &snapshot)
                }) {
                    Ok(_) => {
                        let now = chrono::Utc::now().timestamp();
                        let mut st = store::load(&data_dir);
                        st.last_sync = now;
                        st.last_error.clear();
                        let _ = store::save(&data_dir, &st);
                    }
                    Err(e) => {
                        store::note_error(&data_dir, &e);
                        let _ = app.emit("cloud-runs", ());
                    }
                }
            }
            drop(push_guard);
            if client.revoked() {
                on_revoked(&app, &st.token);
                continue;
            }

            // 放在最后：拉结果出任何岔子都不能让上面的心跳与快照受影响。
            // 本机没有云端任务时不发这个空请求（旧状态还要补一次游标初始化）。
            if has_cloud_tasks || had_cloud_tasks || st.cloud_runs_since <= 0 {
                pull_runs(&app, &client, &mut runs_error);
            }
            // 升级后一次性回填旧日志里的云端失败原因；已经补过就直接返回，
            // 不管现在还有没有云端任务（任务可能已切回本地，旧记录还在日志里）。
            if !st.cloud_detail_backfilled {
                backfill_legacy_details(&app, &client, &data_dir);
            }
            had_cloud_tasks = has_cloud_tasks;
            if client.revoked() {
                on_revoked(&app, &st.token);
            }
        }
    });
}

/// 云端不再认这台电脑的令牌：设备在网页上被吊销，或云端账号被停用、被注销。
///
/// 云端那边已经不跑这台设备的任务了，这里再标着「由云端执行」就是云端不跑、本机也不跑。
/// 所以按断开的规矩收尾：任务全部改回本地执行，配对状态清掉，留一句说明给云端面板，
/// 再告诉界面一声 —— 这不是用户在界面上做的操作，不说的话任务就无声无息地换了地方跑。
fn on_revoked(app: &AppHandle, rejected: &str) {
    let state = app.state::<AppState>();
    let data_dir = state.data_dir.clone();
    let st = store::load(&data_dir);
    if !revocation_still_applies(&st, rejected) {
        return;
    }
    let (flipped, unsaved) = creds::after_revoked(app);
    let mut next = store::disconnected(&st);
    next.revoked_notice = revoked_notice(flipped, unsaved.as_deref());
    // 连接状态没存上就不发事件：下一轮还会撞上同一个 401，从头再来一遍
    if let Err(e) = store::save(&data_dir, &next) {
        log::warn!("云端已不认这台电脑，但连接状态没能更新: {e}");
        return;
    }
    log::info!("云端不再认这台电脑的设备令牌：{flipped} 个任务改回在本机执行，已断开");
    let _ = crate::run_log::append_cloud_event(&data_dir, "设备授权失效", &next.revoked_notice);
    let _ = app.emit("cloud-runs", ());
    let _ = app.emit("cloud-revoked", json!({ "notice": next.revoked_notice }));
}

/// 撞上 401 的那只令牌还是不是现在用的：用户已经手动断开，或者刚重新配了对，
/// 这一次就不作数，不能把新的配对清掉。
fn revocation_still_applies(st: &CloudState, rejected: &str) -> bool {
    st.paired() && st.token == rejected
}

/// 留给云端面板的一句话：出了什么事、任务怎么样了。
fn revoked_notice(flipped: usize, unsaved: Option<&str>) -> String {
    const HEAD: &str = "云端不再认这台电脑（设备已在网页上被吊销，或云端账号被停用）。";
    match (flipped, unsaved) {
        (0, _) => HEAD.to_string(),
        (n, Some(e)) => format!(
            "{HEAD}由云端执行的 {n} 个任务没能改回本地执行（配置保存失败：{e}），\
             重启后请在任务卡上手动关闭「由云端执行」"
        ),
        (n, None) => {
            format!("{HEAD}{n} 个任务已切回本机，无法核实交接结果的任务已暂停，请核实后再启用。")
        }
    }
}

#[cfg(test)]
mod tests;
