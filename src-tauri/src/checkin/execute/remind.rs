use super::*;

/// 还需要人去站点核对的某一天签到。不含凭据：账号只有脱敏标签。
#[derive(Debug, Clone, serde::Serialize)]
pub struct UnverifiedDay {
    /// 登记的业务键；确认核对时原样传回
    pub key: String,
    pub site: String,
    pub account: String,
    pub business_day: String,
    pub trigger: String,
    pub detail: String,
}

/// 「待核实」的提醒保留多久：隔了太久的早已无从核对。
pub(super) const UNVERIFIED_REMIND_SECS: i64 = 7 * 24 * 3600;

/// 还需要人去站点核对的签到。
///
/// 通知只弹一次，而「去站点核对」要人去做；之后的触发又只会留下一条
/// 「已跳过」。所以由界面读这份清单常驻提醒，直到用户确认核对过。
pub fn unverified(data_dir: &Path, cfg: &AppConfig, now: DateTime<Local>) -> Vec<UnverifiedDay> {
    let now_ts = now.timestamp();
    let mut l = ledger::load(data_dir);
    ledger::prune(&mut l, now_ts);
    ledger::unverified(&l, now_ts, UNVERIFIED_REMIND_SECS)
        .into_iter()
        .filter_map(|(key, entry)| {
            // 切片是从 `key` 里借出来的，先换成自有字符串，`key` 本身后面还要用
            let (site, account, _item, day) = ledger::parse_biz_key(&key)?;
            let (site, account, day) = (site.to_string(), account.to_string(), day.to_string());
            let tpl = template::resolve(cfg, &site)?;
            // 授权已经解绑时没有标签可显示，只报站点与日期
            let account = cfg
                .site_connections
                .iter()
                .find(|c| c.template == tpl.id && c.account_id == account)
                .map(|c| c.account_label.clone())
                .unwrap_or_default();
            let detail = match entry.outcome {
                Some(CheckinOutcome::NeedsVerification { detail }) => detail,
                _ => String::new(),
            };
            Some(UnverifiedDay {
                key,
                site: tpl.label.clone(),
                account,
                business_day: day,
                trigger: entry.trigger,
                detail,
            })
        })
        .collect()
}

/// 用户确认已经去站点核对过。只有「待核实」的登记才会被标记；
/// 返回是否真的改动了登记。
pub fn acknowledge(data_dir: &Path, key: &str) -> bool {
    let mut l = ledger::load(data_dir);
    if !ledger::acknowledge(&mut l, key) {
        return false;
    }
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
