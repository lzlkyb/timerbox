use super::*;

/// 网页触发一条命令：走与手动执行相同的入口，结果回执给云端。
pub(super) fn run_command(app: &AppHandle, client: &CloudClient, cmd: &Command) {
    let task = {
        let state = app.state::<AppState>();
        let cfg = state
            .config
            .lock()
            .map(|c| c.clone())
            .unwrap_or_else(|e| e.into_inner().clone());
        cfg.tasks.iter().find(|t| t.id == cmd.task).map(|t| t.cloud)
    };
    let (status, detail) = match task {
        None => ("failed", "桌面端没有这个任务（可能已删除）".to_string()),
        // 由云端执行的任务不在这台电脑上跑。新服务器不会给它排命令，
        // 这里防的是还没更新的旧服务器 —— 不能照着命令在本机再跑一遍。
        Some(true) => ("failed", "该任务已改为云端执行".to_string()),
        Some(false) => {
            log::info!("云端触发任务 {}", cmd.task);
            let s = crate::commands::trigger_task(app, &cmd.task, "云端触发");
            let detail = format!("成功 {}/{}", s.success, s.total);
            let status = if s.total > 0 && s.failed == 0 {
                "done"
            } else {
                "failed"
            };
            (status, detail)
        }
    };
    if let Err(e) = client.ack(&cmd.id, status, &detail) {
        log::warn!("命令回执失败 {}: {e}", cmd.id);
    }
}

/// 这条记录是不是还没记过。
///
/// `since` 是已经记到的那一秒，`edge` 是那一秒里记过的运行 id。查询会回看一秒
/// （见 [`pull_runs`]），所以那一秒里记过的会再来一次，靠 id 认出来。
pub(super) fn is_unseen(run: &Value, since: i64, edge: &[String]) -> bool {
    let Some(id) = run["id"].as_str().filter(|id| !id.is_empty()) else {
        // 连 id 都没有的条目没法记（记了也没法去重），只能跳过
        return false;
    };
    match run["created_at"].as_i64() {
        Some(at) if at > since => true,
        Some(at) if at == since => !edge.iter().any(|seen| seen == id),
        _ => false,
    }
}

/// 没记过的云端记录，按发生的先后（旧的在前）换成运行日志里的条目。
///
/// 切回本机后仍可接收带账号标识的 WorkBuddy 回执（见 [`run_log::make_cloud_record`]）。
/// 别的设备的、已经删掉的任务的记录直接略过。
pub(super) fn cloud_records(runs: &[Value], st: &CloudState, cfg: &AppConfig) -> Vec<RunRecord> {
    let mut fresh: Vec<&Value> = runs
        .iter()
        .filter(|run| is_unseen(run, st.cloud_runs_since, &st.cloud_run_edge))
        .collect();
    fresh.sort_by_key(|run| run["created_at"].as_i64().unwrap_or(i64::MAX));
    fresh
        .into_iter()
        .filter_map(|run| run_log::make_cloud_record(cfg, run))
        .collect()
}

/// 游标推进到这批里最新的一秒；那一秒里出现过的运行 id 记进名单。
/// 没有变化就不写盘 —— 回看的那一秒每次都会被重新读出来，属正常。
pub(super) fn advance_cursor(
    data_dir: &Path,
    st: &mut CloudState,
    runs: &[Value],
) -> Result<(), String> {
    let Some(latest) = runs
        .iter()
        .filter_map(|run| run["created_at"].as_i64())
        .max()
    else {
        return Ok(());
    };
    if latest < st.cloud_runs_since {
        return Ok(());
    }
    let edge: Vec<String> = runs
        .iter()
        .filter(|run| run["created_at"].as_i64() == Some(latest))
        .filter_map(|run| run["id"].as_str().filter(|id| !id.is_empty()))
        .map(str::to_string)
        .collect();
    if latest == st.cloud_runs_since && edge == st.cloud_run_edge {
        return Ok(());
    }
    st.cloud_runs_since = latest;
    st.cloud_run_edge = edge;
    store::save(data_dir, st).map_err(|e| e.to_string())
}

/// 把云端执行的结果记进本地运行日志，「执行日志」页面上就能看到它们。
///
/// 读到哪了记在 `CloudState` 里（游标 + 那一秒里记过的 id），落盘保存，重启不会重复记。
/// 失败只记日志（同一个失败只记一次），不影响同步循环。
pub(super) fn pull_runs(app: &AppHandle, client: &CloudClient, last_error: &mut String) {
    match pull_once(app, client) {
        Ok(None) => {}
        Ok(Some(_)) => {
            last_error.clear();
        }
        Err(e) => {
            if *last_error != e {
                log::warn!("拉取云端执行结果失败: {e}");
                let _ = crate::run_log::append_cloud_event(
                    &app.state::<AppState>().data_dir,
                    "拉取执行结果失败",
                    &e,
                );
                *last_error = e;
                let _ = app.emit("cloud-runs", ());
            }
        }
    }
}

/// [`pull_runs`] 的一轮。`Ok(None)`：本地正忙着执行，这一轮先不记（游标不动，下一轮接着读）。
pub(super) fn pull_once(app: &AppHandle, client: &CloudClient) -> Result<Option<usize>, String> {
    let state = app.state::<AppState>();
    let data_dir = state.data_dir.clone();
    let mut st = store::load(&data_dir);
    if st.cloud_runs_since <= 0 {
        // 配对时就置成了「现在」。这里是给升级前就配对好的旧状态补上：从现在读起，
        // 更早的记录不是这台设备托付给云端跑出来的，不回放。
        st.start_cloud_runs_at(chrono::Utc::now().timestamp());
        return store::save(&data_dir, &st)
            .map(|_| Some(0))
            .map_err(|e| e.to_string());
    }
    // 回看一秒：同一秒里晚写入的记录，严格大于的查询会把它永远漏掉
    let runs = client.cloud_runs(st.cloud_runs_since - 1)?;
    let cfg = state
        .config
        .lock()
        .map(|c| c.clone())
        .unwrap_or_else(|e| e.into_inner().clone());
    let fresh = cloud_records(&runs, &st, &cfg);
    let count = fresh.len();
    if !fresh.is_empty() {
        // 运行日志是「读出 → 改 → 写回」，与任务执行共用同一个文件：排在执行锁后面。
        let Some(_run) = try_acquire(&state.run_lock, Duration::from_secs(2)) else {
            return Ok(None);
        };
        // 记录的 id 取自服务器那边，已经记过的会被跳过 —— 游标没存上也不会记成两遍
        let added = run_log::append_new(&data_dir, fresh).map_err(|e| e.to_string())?;
        if added > 0 {
            log::info!("记下 {added} 条云端执行的结果");
            // 界面正开着日志页时刷新列表。不弹提示：电脑关机期间攒下的结果
            // 会在开机后一起到，一条条弹出来只会刷屏。
            let _ = app.emit("cloud-runs", ());
        }
    }
    // 先记后推游标：中间出岔子时宁可下一轮重读同一段，也不能漏记
    advance_cursor(&data_dir, &mut st, &runs)?;
    Ok(Some(count))
}

/// 回填在旧云端（不返回 `detail`）上最多试几次：每轮同步都会重问的话，旧云端永远不升级，
/// 就会每 30 秒发一次历史查询。正常升级顺序是先升云端再升桌面端，这里用不上。
const BACKFILL_TRIES: u8 = 20;

/// 升级后一次性回填：旧版本落进日志的云端失败记录只有套话（「具体原因见云端网页」），
/// 现在服务端在 `/api/device/runs` 里带了真实原因，回头把最近 7 天已有的旧记录补上。
///
/// 失败不置位、不影响主同步，下一轮重试（旧云端重试次数有上限）。只改写属于旧套话的
/// 记录，其它一条不动。由同步循环在「有云端任务」之外也会调用：用户可能刚把任务切回
/// 本地，旧记录还躺着。
pub(super) fn backfill_legacy_details(app: &AppHandle, client: &CloudClient, data_dir: &Path) {
    let mut st = store::load(data_dir);
    if st.cloud_detail_backfilled
        || st.cloud_runs_since <= 0
        || st.cloud_detail_backfill_tries >= BACKFILL_TRIES
    {
        return;
    }
    // 从 7 天前开始读到游标前一秒：不回放，只取已有历史那一段
    let since = (st.cloud_runs_since - 7 * 24 * 3600).max(1);
    let runs = match client.cloud_runs_between(since, st.cloud_runs_since) {
        Ok(runs) => runs,
        Err(e) => {
            log::warn!("回填云端执行记录原因失败: {e}");
            st.cloud_detail_backfill_tries = st.cloud_detail_backfill_tries.saturating_add(1);
            let _ = store::save(data_dir, &st);
            return;
        }
    };
    if runs.is_empty() {
        st.cloud_detail_backfilled = true;
        let _ = store::save(data_dir, &st);
        return;
    }
    // 旧云端（没有 detail 字段的版本）回了也没带原因：记一次尝试，云端升级后下一轮再补
    if !runs.iter().any(|run| run["detail"].is_string()) {
        st.cloud_detail_backfill_tries = st.cloud_detail_backfill_tries.saturating_add(1);
        log::info!(
            "云端未返回执行原因（旧版本），回填暂缓（尝试 {}/{}）",
            st.cloud_detail_backfill_tries,
            BACKFILL_TRIES
        );
        let _ = store::save(data_dir, &st);
        return;
    }
    let state = app.state::<AppState>();
    let cfg = state
        .config
        .lock()
        .map(|c| c.clone())
        .unwrap_or_else(|e| e.into_inner().clone());
    let Some(_run) = try_acquire(&state.run_lock, Duration::from_secs(2)) else {
        return;
    };
    match run_log::backfill_details(data_dir, &runs, &cfg) {
        Ok(changed) => {
            if changed > 0 {
                log::info!("回填了 {changed} 条云端执行记录的真实原因");
                let _ = app.emit("cloud-runs", ());
            }
            mark_backfilled(data_dir);
        }
        Err(e) => log::warn!("回填云端执行记录原因失败: {e}"),
    }
}

/// 只改这一个字段：走 `edit` 的「重读 → 改一处 → 写回」，不会覆盖别的线程
/// 同时写进去的字段（如 `cred_issues`、`last_error`）。
fn mark_backfilled(data_dir: &Path) {
    let mut st = store::load(data_dir);
    st.cloud_detail_backfilled = true;
    if let Err(e) = store::save(data_dir, &st) {
        log::warn!("保存回填标记失败: {e}");
    }
}

pub(super) fn hash_json(v: &Value) -> String {
    let mut h = DefaultHasher::new();
    serde_json::to_vec(v).unwrap_or_default().hash(&mut h);
    format!("{:x}", h.finish())
}

/// 设备名：优先用 Windows 的计算机名，读不到就用一个人话默认值。
pub fn default_device_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "我的电脑".into())
}
