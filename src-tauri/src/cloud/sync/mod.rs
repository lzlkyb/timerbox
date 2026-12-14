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
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

mod pull;

pub use pull::*;

/// 心跳周期：网页点了「立即执行」，最多等这么久。
const TICK: Duration = Duration::from_secs(30);

/// 没变化也每小时推一次，防止云端数据被误清后一直空着。
const FULL_PUSH_SECS: i64 = 3600;

/// 读不到时区名时的退路：云端自己的默认值也是它。
const FALLBACK_TIMEZONE: &str = "Asia/Shanghai";

/// 手动同步与后台同步可能同时发生，串行化，免得来回覆盖 last_sync。
static PUSH_LOCK: Mutex<()> = Mutex::new(());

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
fn snapshot_json(cfg: &AppConfig, cloud_tasks_only: bool) -> Value {
    let now = chrono::Utc::now().timestamp();
    let timezone = local_timezone();
    let tasks: Vec<Value> = cfg
        .tasks
        .iter()
        .filter(|t| !cloud_tasks_only || t.cloud)
        .filter_map(|t| {
            let (kind, template_id, connection_local_id, cloud_capable) = match &t.spec {
                // 人工提醒只在本机运行。云端不接受此类型，混入会导致整份快照被拒收。
                TaskSpec::DailyCheckin{..} if !t.cloud => return None,
                TaskSpec::DailyCheckin{site} => (site.kind(), Value::Null, Value::Null, true),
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
            Some(json!({
                "local_id": t.id,
                "kind": kind,
                "name": t.name,
                "executor": if t.cloud && cloud_capable { "cloud" } else { "local" },
                "enabled": t.enabled,
                "schedule": t.schedule,
                "template_id": template_id,
                "connection_local_id": connection_local_id,
                "cloud_capable": cloud_capable,
                "timezone": if matches!(t.spec,TaskSpec::DailyCheckin{..}) { FALLBACK_TIMEZONE } else { &timezone },
                "updated_at": now,
            }))
        })
        .collect();
    json!({ "schema": 1, "tasks": tasks })
}

/// 立刻推一轮快照。失败时把原因记进 `last_error`，不弹窗、不阻塞执行。
pub fn push(app: &AppHandle) -> Result<usize, String> {
    let _guard = PUSH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let state = app.state::<AppState>();
    let data_dir = state.data_dir.clone();
    let st = store::load(&data_dir);
    if !st.paired() {
        return Err("还没有连接云端".into());
    }
    let cfg = state
        .config
        .lock()
        .map(|c| c.clone())
        .unwrap_or_else(|e| e.into_inner().clone());
    let tasks = snapshot_json(&cfg, st.cloud_tasks_only)["tasks"].clone();
    let client = CloudClient::new(&st.server_origin(), &st.token)?;
    let n = match client.snapshot(&tasks) {
        Ok(n) => n,
        Err(e) => {
            store::note_error(&data_dir, &e);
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
        let mut last_hash = String::new();
        let mut last_push: i64 = 0;
        // 上一次拉云端执行结果失败的原因。同一个失败每 30 秒重来一次，只记第一次
        let mut runs_error = String::new();
        loop {
            std::thread::sleep(TICK);
            if app.state::<AppState>().quitting.load(Ordering::SeqCst) {
                return;
            }
            let state = app.state::<AppState>();
            let data_dir = state.data_dir.clone();
            let st = store::load(&data_dir);
            if !st.paired() {
                last_hash.clear();
                continue;
            }
            let client = match CloudClient::new(&st.server_origin(), &st.token) {
                Ok(c) => c,
                Err(e) => {
                    store::note_error(&data_dir, &e);
                    continue;
                }
            };

            match client.heartbeat() {
                Ok(commands) => {
                    for cmd in commands {
                        run_command(&app, &client, &cmd);
                    }
                }
                Err(e) => store::note_error(&data_dir, &e),
            }
            // 云端已经不认这台电脑：收尾之后这一轮就不用往下做了
            if client.revoked() {
                on_revoked(&app, &st.token);
                continue;
            }

            // 整份替换会删除缺失的任务，后台旧快照不能越过用户刚完成的切换。
            let push_guard = PUSH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let tasks = {
                let state = app.state::<AppState>();
                let cfg = state
                    .config
                    .lock()
                    .map(|c| c.clone())
                    .unwrap_or_else(|e| e.into_inner().clone());
                snapshot_json(&cfg, st.cloud_tasks_only)["tasks"].clone()
            };
            let hash = hash_json(&tasks);
            let now = chrono::Utc::now().timestamp();
            if hash != last_hash || now - last_push >= FULL_PUSH_SECS {
                match client.snapshot(&tasks) {
                    Ok(_) => {
                        last_hash = hash;
                        last_push = now;
                        let mut st = store::load(&data_dir);
                        st.last_sync = now;
                        st.last_error.clear();
                        let _ = store::save(&data_dir, &st);
                    }
                    Err(e) => store::note_error(&data_dir, &e),
                }
            }
            drop(push_guard);
            if client.revoked() {
                on_revoked(&app, &st.token);
                continue;
            }

            // 放在最后：拉结果出任何岔子都不能让上面的心跳与快照受影响
            pull_runs(&app, &client, &mut runs_error);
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
        (n, None) => format!("{HEAD}原来由云端执行的 {n} 个任务已改回在这台电脑上运行。"),
    }
}

#[cfg(test)]
mod tests;
