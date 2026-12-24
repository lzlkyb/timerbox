//! 签到提交登记：按「站点 + 账号 + 签到项 + 业务日」记录一次签到提交到了哪一步。
//!
//! 两层去重，解决两类重复：
//!
//! 1. **业务键**（[`BizKey`]）—— 防止同一天对同一账号重复提交。手动「执行」、
//!    定时触发、失败重试、补跑都走同一个键，谁先提交谁占住这一天。
//! 2. **计划实例**（`任务 id + 计划时刻`）—— 防止同一个计划实例被执行两遍
//!    （重启后的补跑、监管线程重启后的重复触发）。
//!
//! 三个阶段：
//!
//! | 阶段 | 含义 | 重启后的处理 |
//! | --- | --- | --- |
//! | [`Phase::Prepared`] | 已登记，还没发出登录/签到动作 | 什么都没发生，可以重来 |
//! | [`Phase::Submitted`] | 动作已发出，还没拿到回执 | **不能盲目重来**：先回查，查不到标「待核实」 |
//! | [`Phase::Settled`] | 已有结论 | 当天不再提交 |
//!
//! `Prepared -> Submitted` 必须在动作发出**之前**落盘。写反了（先提交再登记）
//! 就会出现「站点已经签了、本机还以为没提交」，重启后再登录一次 —— 也就是这份
//! 登记要防的那种不一致。
//!
//! 明文 JSON：只有脱敏账号标识和结论，不含凭据。

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::checkin::result::CheckinOutcome;

const DATA_FILE: &str = "checkin_ledger.json";
/// 过期记录保留天数。业务日一过，登记就没有去重意义了。
const KEEP_SECS: i64 = 35 * 24 * 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    Prepared,
    Submitted,
    Settled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayEntry {
    pub phase: Phase,
    /// 最近一次持有这条登记的计划实例
    pub instance: String,
    pub trigger: String,
    #[serde(default)]
    pub outcome: Option<CheckinOutcome>,
    /// Unix 秒
    pub updated_at: i64,
    /// 「结果待核实」已经被用户确认过（他去站点核对过了）。
    ///
    /// 确认之前界面上一直有提醒：通知只弹一次，而「去站点核对」要人去做；
    /// 之后的触发又只会留下一条灰色的「已跳过」，把待核实这件事盖过去。
    #[serde(default)]
    pub acknowledged: bool,
    /// 后台自动核对已经尝试了几轮（含自动复查触发）。上限由执行器控制。
    #[serde(default)]
    pub rechecks: u32,
    /// 上一次自动核对的时间（Unix 秒）。用来拉开重试间隔。
    #[serde(default)]
    pub last_recheck_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ledger {
    #[serde(default)]
    pub version: u32,
    /// 业务键 -> 当日登记
    #[serde(default)]
    pub days: BTreeMap<String, DayEntry>,
    /// 计划实例 -> 已落定的结论
    #[serde(default)]
    pub instances: BTreeMap<String, CheckinOutcome>,
}

/// 业务键。站点日切时区尚未核实时，`day` 取任务计划日。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BizKey {
    pub site: String,
    pub account: String,
    pub item: String,
    /// YYYY-MM-DD
    pub day: String,
}

impl BizKey {
    pub fn key(&self) -> String {
        format!("{}|{}|{}|{}", self.site, self.account, self.item, self.day)
    }
}

/// 计划实例标识：手动运行没有计划时刻，用触发时刻区分。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanRef {
    Slot(i64),
    Manual(i64),
}

impl PlanRef {
    pub fn id(&self) -> String {
        match self {
            Self::Slot(ts) => format!("slot-{ts}"),
            Self::Manual(ts) => format!("manual-{ts}"),
        }
    }
}

pub fn instance_key(task_id: &str, plan: PlanRef) -> String {
    format!("{task_id}|{}", plan.id())
}

/// [`claim`] 的结果：这次触发能不能提交。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Permit {
    /// 可以提交，登记已写成 `Prepared`。
    Fresh,
    /// 已经处理过，不再提交。
    DoneAlready {
        outcome: Option<CheckinOutcome>,
        trigger: String,
    },
    /// 上一次提交后没有拿到回执。不能重复提交，要先回查或标记待核实。
    Unresolved {
        instance: String,
        trigger: String,
        at: i64,
    },
}

pub fn data_file(data_dir: &Path) -> PathBuf {
    data_dir.join(DATA_FILE)
}

pub fn load(data_dir: &Path) -> Ledger {
    let raw = match fs::read(data_file(data_dir)) {
        Ok(v) => v,
        Err(_) => return Ledger::default(),
    };
    // 文件损坏或读不出来时按「没有登记」处理：宁可多登录一次（站点只会回答
    // 「已签到」），也不能因为一份本地记录坏了就一直不执行。
    serde_json::from_slice(&raw).unwrap_or_default()
}

pub fn save(data_dir: &Path, ledger: &Ledger) -> Result<()> {
    let json = serde_json::to_vec_pretty(ledger).context("序列化签到登记失败")?;
    crate::atomic::write(&data_file(data_dir), &json).context("写入签到登记失败")
}

/// 尝试占用业务键。成功时把登记写成 `Prepared`。
pub fn claim(l: &mut Ledger, key: &BizKey, instance: &str, trigger: &str, now: i64) -> Permit {
    // 同一个计划实例已经有结论：不重复执行。
    if let Some(outcome) = l.instances.get(instance).cloned() {
        return Permit::DoneAlready {
            outcome: Some(outcome),
            trigger: "同一计划实例".into(),
        };
    }
    let permit = match l.days.get(&key.key()) {
        None => Permit::Fresh,
        Some(e) => match e.phase {
            // 上一个进程在提交之前就退出了：站点那边什么都没发生，接管即可。
            Phase::Prepared => Permit::Fresh,
            Phase::Submitted => Permit::Unresolved {
                instance: e.instance.clone(),
                trigger: e.trigger.clone(),
                at: e.updated_at,
            },
            Phase::Settled => Permit::DoneAlready {
                outcome: e.outcome.clone(),
                trigger: e.trigger.clone(),
            },
        },
    };
    if permit == Permit::Fresh {
        l.days.insert(
            key.key(),
            DayEntry {
                phase: Phase::Prepared,
                instance: instance.to_string(),
                trigger: trigger.to_string(),
                outcome: None,
                updated_at: now,
                acknowledged: false,
                rechecks: 0,
                last_recheck_at: now,
            },
        );
    }
    permit
}

/// 动作即将发出：登记推进到 `Submitted`。
///
/// 返回 false 表示登记不属于这个实例（不应发生），调用方必须放弃提交。
pub fn mark_submitted(l: &mut Ledger, key: &BizKey, instance: &str, now: i64) -> bool {
    let Some(e) = l.days.get_mut(&key.key()) else {
        return false;
    };
    if e.instance != instance {
        return false;
    }
    e.phase = Phase::Submitted;
    e.updated_at = now;
    true
}

/// 写入结论。业务日与计划实例同时落定。
pub fn settle(l: &mut Ledger, key: &BizKey, instance: &str, outcome: &CheckinOutcome, now: i64) {
    l.days.insert(
        key.key(),
        DayEntry {
            phase: Phase::Settled,
            instance: instance.to_string(),
            trigger: l
                .days
                .get(&key.key())
                .map(|e| e.trigger.clone())
                .unwrap_or_default(),
            outcome: Some(outcome.clone()),
            updated_at: now,
            acknowledged: false,
            rechecks: 0,
            last_recheck_at: 0,
        },
    );
    l.instances.insert(instance.to_string(), outcome.clone());
}

/// 提交之前失败了：撤销本实例的 `Prepared`，让重试可以重新占用。
///
/// 只撤销 `Prepared`。已经 `Submitted` 的登记不能用这个函数抹掉 —— 那等于
/// 把「结果不明」当成「没提交过」。
pub fn release(l: &mut Ledger, key: &BizKey, instance: &str) {
    let k = key.key();
    let stale = l
        .days
        .get(&k)
        .is_some_and(|e| e.phase == Phase::Prepared && e.instance == instance);
    if stale {
        l.days.remove(&k);
    }
}

/// 提交登记作废：动作其实没有发出去，适配器有正面证据（没有新窗口、没有跳转、
/// 没有回调请求）。这条登记不该继续占着业务日。
///
/// 与 [`release`] 的分工：`release` 用于提交**之前**的失败；这里用于 `before_submit`
/// 已经落盘之后、适配器又确定了「什么都没发生」的失败。只接受自己声明
/// 「不落定业务日」的结论（`SiteRejected` / `Retryable`）—— 其余结论必须走
/// [`settle`]，不能借这个口子把「结果不明」洗成「没提交过」。
pub fn abort(l: &mut Ledger, key: &BizKey, instance: &str, outcome: &CheckinOutcome) {
    let k = key.key();
    let ours = l.days.get(&k).is_some_and(|e| e.instance == instance);
    if ours && !outcome.settles_day() {
        l.days.remove(&k);
    }
}

/// 回查之后给一条悬而未决的登记补结论（不管它原来是哪个实例提交的）。
pub fn resolve(l: &mut Ledger, key: &BizKey, outcome: &CheckinOutcome, now: i64) {
    let k = key.key();
    let (instance, trigger) = l
        .days
        .get(&k)
        .map(|e| (e.instance.clone(), e.trigger.clone()))
        .unwrap_or_default();
    l.days.insert(
        k,
        DayEntry {
            phase: Phase::Settled,
            instance: instance.clone(),
            trigger,
            outcome: Some(outcome.clone()),
            updated_at: now,
            acknowledged: false,
            rechecks: 0,
            last_recheck_at: 0,
        },
    );
    if !instance.is_empty() {
        l.instances.insert(instance, outcome.clone());
    }
}

/// 仅供测试模拟跨日，生产环境不因一次阴性回读重开当天。
///
/// 同时清掉这一天对应的实例登记：手动执行的实例键按秒取时间戳，同一秒内
/// 重开后再跑会撞上旧实例而被判成「同一计划实例已经执行过」。
#[cfg(test)]
pub fn reopen(l: &mut Ledger, key: &BizKey) {
    if let Some(entry) = l.days.remove(&key.key()) {
        l.instances.remove(&entry.instance);
    }
}

/// 这条结论是不是「现在还不知道有没有签到」：结果待核实，或签到待确认。
///
/// 两种都要人去站点看一眼，提醒与确认的口径必须一致 —— 只认其中一种，
/// 另一种就会卡在任务卡上只剩「查看结果」。
pub fn is_pending(outcome: Option<&CheckinOutcome>) -> bool {
    matches!(
        outcome,
        Some(CheckinOutcome::NeedsVerification { .. } | CheckinOutcome::Unconfirmed { .. })
    )
}

/// 所有还没定论（待核实 / 待确认）的登记，含用户已经确认过的。
///
/// 比 `within` 更早的不列：隔了太久的早已无从核对，一直挂着只会变成背景噪声。
/// 界面要靠「已确认」的那几条把任务卡上的待处理收起来。
pub fn pending_days(l: &Ledger, now: i64, within: i64) -> Vec<(String, DayEntry)> {
    l.days
        .iter()
        .filter(|(_, e)| {
            e.phase == Phase::Settled
                && is_pending(e.outcome.as_ref())
                && now - e.updated_at < within
        })
        .map(|(k, e)| (k.clone(), e.clone()))
        .collect()
}

/// 自动核对够格的待核实 / 待确认登记。
///
/// - 只挑业务日在 `days` 里的（状态接口只能回答「今天」，回查历史日没有意义）
/// - 用户已确认的不再自动核对
/// - 超过 `max_attempts` 轮、或距上次尝试不到 `gap` 秒的跳过
pub fn auto_due(
    l: &Ledger,
    days: &[&str],
    now: i64,
    gap: i64,
    max_attempts: u32,
) -> Vec<(String, DayEntry)> {
    l.days
        .iter()
        .filter(|(k, e)| {
            e.phase == Phase::Settled
                && !e.acknowledged
                && is_pending(e.outcome.as_ref())
                && e.rechecks < max_attempts
                && now - e.last_recheck_at >= gap
                && parse_biz_key(k).is_some_and(|(_, _, _, d)| days.contains(&d))
        })
        .map(|(k, e)| (k.clone(), e.clone()))
        .collect()
}

/// 记一轮自动核对尝试（没拿到「已签到」结论时调用），限制后台重复开浏览器。
pub fn note_recheck(l: &mut Ledger, key: &str, now: i64) {
    if let Some(e) = l.days.get_mut(key) {
        e.rechecks = e.rechecks.saturating_add(1);
        e.last_recheck_at = now;
    }
}

/// 仍需要人去站点核对的登记：结论是「待核实」或「待确认」，且用户还没确认过。
pub fn unverified(l: &Ledger, now: i64, within: i64) -> Vec<(String, DayEntry)> {
    pending_days(l, now, within)
        .into_iter()
        .filter(|(_, e)| !e.acknowledged)
        .collect()
}

/// 用户确认已经核对过某一天的签到结果。只有「待核实 / 待确认」的登记才需要、
/// 也才允许确认。返回是否真的改动了登记。
pub fn acknowledge(l: &mut Ledger, key: &str) -> bool {
    match l.days.get_mut(key) {
        Some(e) if !e.acknowledged && is_pending(e.outcome.as_ref()) => {
            e.acknowledged = true;
            true
        }
        _ => false,
    }
}

/// 提交后没有回执、仍在等待处理的登记（业务键 + 登记内容）。
pub fn open_submissions(l: &Ledger) -> Vec<(String, DayEntry)> {
    l.days
        .iter()
        .filter(|(_, e)| e.phase == Phase::Submitted)
        .map(|(k, e)| (k.clone(), e.clone()))
        .collect()
}

/// 清掉遗留的 `Prepared`：进程已经不在了，这些登记对应的动作从未发出。
pub fn clear_prepared(l: &mut Ledger) -> usize {
    let stale: Vec<String> = l
        .days
        .iter()
        .filter(|(_, e)| e.phase == Phase::Prepared)
        .map(|(k, _)| k.clone())
        .collect();
    for k in &stale {
        l.days.remove(k);
    }
    stale.len()
}

/// 清理过期登记。
pub fn prune(l: &mut Ledger, now: i64) {
    l.days.retain(|_, e| now - e.updated_at < KEEP_SECS);
    l.instances.retain(|k, _| {
        let ts = k
            .rsplit('|')
            .next()
            .and_then(|p| p.rsplit_once('-'))
            .and_then(|(_, t)| t.parse::<i64>().ok());
        ts.is_none_or(|t| now - t < KEEP_SECS)
    });
}

/// 把业务键拆回字段，供启动恢复时定位任务与连接。
pub fn parse_biz_key(key: &str) -> Option<(&str, &str, &str, &str)> {
    let mut it = key.splitn(4, '|');
    let site = it.next()?;
    let account = it.next()?;
    let item = it.next()?;
    let day = it.next()?;
    (!site.is_empty() && !day.is_empty()).then_some((site, account, item, day))
}

/// 计划实例键 -> 任务 id。
pub fn task_of_instance(instance: &str) -> Option<&str> {
    instance.split_once('|').map(|(t, _)| t)
}

#[cfg(test)]
mod tests;
