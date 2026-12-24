//! 后台自动核对：把「结果待核实 / 签到待确认」尽量变成自动的。
//!
//! 这些状态本来就来自「提交后没拿到明确回执」或「流水落账慢」，
//! 绝大多数情况过一会儿就能从站点读到真相。以前只做一次启动回查就等人去点，
//! 于是任务卡上一直挂着「查看结果」。这里改成：当天内按短间隔自动只读回查几次，
//! 一旦查到已签到就自动落成「已签到」并通知界面刷新；始终查不到才留给用户确认。

use super::*;
use std::sync::atomic::Ordering;

/// 自动核对的轮询周期：够短才能接住流水落账延迟，又不至于空转。
const TICK_SECS: u64 = 60;
/// 两轮自动核对之间至少隔这么久（同一条登记）。
const RECHECK_GAP_SECS: i64 = 120;
/// 同一条登记最多自动核对几轮；再多就是站点真的没到账或回查不了。
const MAX_RECHECKS: u32 = 6;

/// 启动后台自动核对线程。
pub fn start_auto_recheck(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_secs(TICK_SECS));
            if app.state::<AppState>().quitting.load(Ordering::SeqCst) {
                return;
            }
            if let Err(e) = one_round(&app) {
                log::warn!("后台签到自动核对出错: {e}");
            }
        }
    });
}

/// 跑一轮：挑出到期能自动核对的待核实 / 待确认，逐条只读回查。
///
/// 返回实际改动了多少条（查到已签到）。拿不到结论也记一轮尝试，避免每 60 秒
/// 就为一个怎么都查不到的站点反复开浏览器。
pub fn one_round(app: &AppHandle) -> Result<usize, String> {
    let state = app.state::<AppState>();
    let cfg = state
        .config
        .lock()
        .map(|c| c.clone())
        .unwrap_or_else(|e| e.into_inner().clone());
    let now_dt = chrono::Local::now();
    // 站点签到按本机日期记业务日，后台签到按北京时间记；两天都算「今天」，
    // 免得时区差一点的日子被漏掉。
    let local_day = now_dt.format("%Y-%m-%d").to_string();
    let beijing_day = crate::runner::beijing_now()
        .get(..10)
        .unwrap_or_default()
        .to_string();
    let mut days = vec![local_day.clone()];
    if beijing_day != local_day {
        days.push(beijing_day);
    }
    let now = now_dt.timestamp();
    let due = {
        let l = checkin::ledger::load(&state.data_dir);
        let day_refs: Vec<&str> = days.iter().map(String::as_str).collect();
        checkin::ledger::auto_due(&l, &day_refs, now, RECHECK_GAP_SECS, MAX_RECHECKS)
    };
    let mut changed = 0usize;
    for (key, _entry) in due {
        let outcome = if key.starts_with("daily:") {
            automatic::recheck_daily(&state, &cfg, &key).map(|r| r.status)
        } else {
            checkin::execute::recheck_site(&state.data_dir, &cfg, &key, now_dt).map(|r| r.status)
        };
        match outcome {
            Ok(status) if status == "already-checked-in" => {
                changed += 1;
                let name = checkin::ledger::parse_biz_key(&key)
                    .map(|(_, account, _, _)| account.to_string())
                    .unwrap_or_default();
                log::info!("签到自动核对：{name} {key} 查到已签到，结论已自动更正");
                // 界面刷新：前端收到这个事件会重新拉状态与日志
                let _ = app.emit("checkin-rechecked", serde_json::json!({ "key": key }));
            }
            Ok(_) => {
                let mut l = checkin::ledger::load(&state.data_dir);
                checkin::ledger::note_recheck(&mut l, &key, now);
                let _ = checkin::ledger::save(&state.data_dir, &l);
            }
            Err(e) => {
                log::warn!("签到自动核对失败: {e}");
                let mut l = checkin::ledger::load(&state.data_dir);
                checkin::ledger::note_recheck(&mut l, &key, now);
                let _ = checkin::ledger::save(&state.data_dir, &l);
            }
        }
    }
    Ok(changed)
}
