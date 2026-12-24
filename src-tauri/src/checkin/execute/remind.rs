use super::*;
use crate::config::TaskSpec;
use crate::run_log;

/// 还需要人去站点核对的某一天签到。不含凭据：账号只有脱敏标签。
#[derive(Debug, Clone, serde::Serialize)]
pub struct UnverifiedDay {
    /// 登记的业务键；确认核对时原样传回
    pub key: String,
    /// 对应任务 id；界面据此把它挂回任务卡（旧登记可能为空）
    pub task_id: String,
    pub site: String,
    pub account: String,
    pub business_day: String,
    pub trigger: String,
    pub detail: String,
}

/// 一条待核对登记（含用户已经确认过的）。界面要据此把任务卡上的待处理收起来。
#[derive(Debug, Clone, serde::Serialize)]
pub struct PendingCheckin {
    pub key: String,
    pub task_id: String,
    pub site: String,
    pub account: String,
    pub business_day: String,
    pub trigger: String,
    pub detail: String,
    pub acknowledged: bool,
}

/// 「待核实」的提醒保留多久：隔了太久的早已无从核对。
pub(super) const UNVERIFIED_REMIND_SECS: i64 = 7 * 24 * 3600;

fn detail_of(outcome: &CheckinOutcome) -> String {
    match outcome {
        CheckinOutcome::NeedsVerification { detail } | CheckinOutcome::Unconfirmed { detail } => {
            detail.clone()
        }
        _ => String::new(),
    }
}

fn within_remind_window(day: &str, now: DateTime<Local>, within_secs: i64) -> bool {
    let Ok(d) = chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d") else {
        return false;
    };
    let diff = now.date_naive().signed_duration_since(d).num_seconds();
    diff >= -86_400 && diff < within_secs
}

/// 后台签到的业务键：站点键加 `daily:` 前缀，账号位放任务 id。
/// 这样它和站点签到的登记能共用一份清单，又不会互相撞键。
pub(crate) fn daily_biz_key(site: crate::daily::Site, task_id: &str, day: &str) -> BizKey {
    BizKey {
        site: format!("daily:{}", site.id()),
        account: task_id.to_string(),
        item: site.kind().to_string(),
        day: day.to_string(),
    }
}

fn daily_site_by_id(id: &str) -> Option<crate::daily::Site> {
    use crate::daily::Site;
    [
        Site::Workbuddy,
        Site::WorkbuddyAi,
        Site::Xingchi,
        Site::Minimax,
        Site::Modelscope,
        Site::Agentrouter,
        Site::AgentrouterClaim,
    ]
    .into_iter()
    .find(|s| s.id() == id)
}

fn describe(
    cfg: &AppConfig,
    key: &str,
    entry: &DayEntry,
    acknowledged: bool,
) -> Option<PendingCheckin> {
    let (site_key, account, _item, day) = ledger::parse_biz_key(key)?;
    let outcome = entry.outcome.as_ref()?;
    if let Some(site_id) = site_key.strip_prefix("daily:") {
        let site = daily_site_by_id(site_id)?;
        let task = cfg.tasks.iter().find(|t| t.id == account);
        return Some(PendingCheckin {
            key: key.to_string(),
            task_id: account.to_string(),
            site: site.label().to_string(),
            account: task.map(|t| t.name.clone()).unwrap_or_default(),
            business_day: day.to_string(),
            trigger: entry.trigger.clone(),
            detail: detail_of(outcome),
            acknowledged,
        });
    }
    // 授权已经解绑时没有标签可显示，只报站点与日期
    let tpl = template::resolve(cfg, site_key)?;
    let conn = cfg
        .site_connections
        .iter()
        .find(|c| c.template == tpl.id && c.account_id == account);
    let account = conn.map(|c| c.account_label.clone()).unwrap_or_default();
    // 任务 id 优先从「这个授权下的站点签到任务」反查：绑定写下的登记
    // 实例键是 `bind|...`，拆不出任务 id，只靠实例键会让卡片对不上。
    let task_id = conn
        .and_then(|c| {
            cfg.tasks.iter().find(|t| {
                matches!(&t.spec, TaskSpec::SiteCheckin { connection, .. } if connection == &c.id)
            })
        })
        .map(|t| t.id.clone())
        .or_else(|| ledger::task_of_instance(&entry.instance).map(str::to_string))
        .unwrap_or_default();
    Some(PendingCheckin {
        key: key.to_string(),
        task_id,
        site: tpl.label.clone(),
        account,
        business_day: day.to_string(),
        trigger: entry.trigger.clone(),
        detail: detail_of(outcome),
        acknowledged,
    })
}

/// 后台签到的旧版本只在运行日志里留下「待核实」，账本里没有登记。
/// 从日志里补出这些待核对项，避免升级后任务卡上仍只剩「查看结果」。
fn from_run_log(
    data_dir: &Path,
    cfg: &AppConfig,
    now: DateTime<Local>,
    existing: &[PendingCheckin],
    book: &ledger::Ledger,
) -> Vec<PendingCheckin> {
    let mut out = Vec::new();
    // 日志按时间倒序。同一任务同一天只认最新一条：后面已经出了确定结论，
    // 前面那条「待核实」就不能再被翻出来当待处理。
    let mut seen: Vec<(String, String)> = Vec::new();
    for record in run_log::load(data_dir) {
        let Some(result) = record.checkin.as_ref() else {
            continue;
        };
        if !record.task_id.is_empty() {
            let pair = (record.task_id.clone(), result.business_day.clone());
            if seen.contains(&pair) {
                continue;
            }
            seen.push(pair);
        }
        if !ledger::is_pending(Some(&result.outcome)) {
            continue;
        }
        if !within_remind_window(&result.business_day, now, UNVERIFIED_REMIND_SECS) {
            continue;
        }
        let task = cfg.tasks.iter().find(|t| t.id == record.task_id);
        let (key, site_label, account) = match task.map(|t| &t.spec) {
            Some(TaskSpec::DailyCheckin { site }) => {
                if result.template_id != site.kind() {
                    continue;
                }
                (
                    daily_biz_key(*site, &record.task_id, &result.business_day).key(),
                    site.label().to_string(),
                    record.task_name.clone(),
                )
            }
            Some(TaskSpec::SiteCheckin {
                template,
                connection,
            }) => {
                let Some(conn) = cfg
                    .site_connections
                    .iter()
                    .find(|c| c.id == *connection && c.template == *template)
                else {
                    continue;
                };
                (
                    BizKey {
                        site: template.clone(),
                        account: conn.account_id.clone(),
                        item: template.clone(),
                        day: result.business_day.clone(),
                    }
                    .key(),
                    result.site.clone(),
                    result.account.clone(),
                )
            }
            // 任务已被删除：用模板 id 与回执里的脱敏账号作降级键，仍让用户能确认这一条
            _ => {
                if result.template_id.is_empty() {
                    continue;
                }
                (
                    BizKey {
                        site: result.template_id.clone(),
                        account: result.account.clone(),
                        item: result.template_id.clone(),
                        day: result.business_day.clone(),
                    }
                    .key(),
                    result.site.clone(),
                    result.account.clone(),
                )
            }
        };
        // 账本里已经有确定结论（比如重新核对确认过已签到）的，旧日志不再补出待核对项
        if book
            .days
            .get(&key)
            .is_some_and(|e| !ledger::is_pending(e.outcome.as_ref()) || e.acknowledged)
        {
            continue;
        }
        // 账本里已经有这一条（同键）或同任务同业务日的待核对项，不再从日志重复补
        if existing.iter().chain(out.iter()).any(|m| {
            m.key == key || (m.task_id == record.task_id && m.business_day == result.business_day)
        }) {
            continue;
        }
        out.push(PendingCheckin {
            key,
            task_id: record.task_id.clone(),
            site: site_label,
            account,
            business_day: result.business_day.clone(),
            trigger: record.trigger.clone(),
            detail: detail_of(&result.outcome),
            acknowledged: false,
        });
    }
    out
}

/// 所有待核对（待核实 / 待确认）的签到，含用户已经确认过的。
pub fn pending(data_dir: &Path, cfg: &AppConfig, now: DateTime<Local>) -> Vec<PendingCheckin> {
    let now_ts = now.timestamp();
    let mut l = ledger::load(data_dir);
    ledger::prune(&mut l, now_ts);
    let out: Vec<PendingCheckin> = ledger::pending_days(&l, now_ts, UNVERIFIED_REMIND_SECS)
        .into_iter()
        .filter_map(|(key, entry)| describe(cfg, &key, &entry, entry.acknowledged))
        .collect();
    let extra = from_run_log(data_dir, cfg, now, &out, &l);
    out.into_iter().chain(extra).collect()
}

/// 还需要人去站点核对的签到。
///
/// 通知只弹一次，而「去站点核对」要人去做；之后的触发又只会留下一条
/// 「已跳过」。所以由界面读这份清单常驻提醒，直到用户确认核对过。
pub fn unverified(data_dir: &Path, cfg: &AppConfig, now: DateTime<Local>) -> Vec<UnverifiedDay> {
    pending(data_dir, cfg, now)
        .into_iter()
        .filter(|m| !m.acknowledged)
        .map(|m| UnverifiedDay {
            key: m.key,
            task_id: m.task_id,
            site: m.site,
            account: m.account,
            business_day: m.business_day,
            trigger: m.trigger,
            detail: m.detail,
        })
        .collect()
}

/// 用户确认已经去站点核对过。只有「待核实 / 待确认」的登记才会被标记；
/// 返回是否真的改动了登记。
///
/// 旧版本只把待核实写在运行日志里、账本里没有登记：这里补一条已确认的登记，
/// 否则那句「已核对」没有地方落。
pub fn acknowledge(data_dir: &Path, key: &str) -> bool {
    let mut l = ledger::load(data_dir);
    if ledger::acknowledge(&mut l, key) {
        persist(data_dir, &l);
        return true;
    }
    if l.days.contains_key(key) {
        return false;
    }
    let Some((site, account, item, day)) = ledger::parse_biz_key(key) else {
        return false;
    };
    let entry = DayEntry {
        phase: ledger::Phase::Settled,
        instance: String::new(),
        trigger: String::new(),
        outcome: Some(CheckinOutcome::NeedsVerification {
            detail: "已人工核对".into(),
        }),
        updated_at: chrono::Local::now().timestamp(),
        acknowledged: true,
        rechecks: 0,
        last_recheck_at: 0,
    };
    l.days.insert(
        BizKey {
            site: site.to_string(),
            account: account.to_string(),
            item: item.to_string(),
            day: day.to_string(),
        }
        .key(),
        entry,
    );
    persist(data_dir, &l);
    true
}

pub(super) fn day_of(ts: i64) -> String {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

/// 业务日取**计划时刻**所在的日子，而不是实际触发的时刻。
/// 23:59 的计划在 00:01 才跑到时，它仍然算前一天的那一次。
pub(super) fn origin_day(origin: Origin, now: DateTime<Local>) -> String {
    match origin {
        Origin::Plan(p) if p.slot_ts > 0 => {
            let planned = day_of(p.slot_ts);
            if planned.is_empty() {
                now.format("%Y-%m-%d").to_string()
            } else {
                planned
            }
        }
        _ => now.format("%Y-%m-%d").to_string(),
    }
}
