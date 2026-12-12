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
        },
    );
    if !instance.is_empty() {
        l.instances.insert(instance, outcome.clone());
    }
}

/// 回查确认「上次并没有签成」之后，重新打开这一天，让后续触发可以再次提交。
///
/// 与 [`release`] 的区别：它作用在一条已经 `Submitted` 的登记上。能调用它的
/// 前提是**回查过站点状态**，而不是猜测。
pub fn reopen(l: &mut Ledger, key: &BizKey) {
    l.days.remove(&key.key());
}

/// 仍需要人去站点核对的登记：结论是「待核实」，且用户还没确认过。
///
/// 比 `within` 更早的不列：隔了太久的早已无从核对，一直挂着只会变成背景噪声。
pub fn unverified(l: &Ledger, now: i64, within: i64) -> Vec<(String, DayEntry)> {
    l.days
        .iter()
        .filter(|(_, e)| {
            e.phase == Phase::Settled
                && !e.acknowledged
                && matches!(e.outcome, Some(CheckinOutcome::NeedsVerification { .. }))
                && now - e.updated_at < within
        })
        .map(|(k, e)| (k.clone(), e.clone()))
        .collect()
}

/// 用户确认已经核对过某一天的签到结果。只有「待核实」的登记才需要、也才允许确认。
/// 返回是否真的改动了登记。
pub fn acknowledge(l: &mut Ledger, key: &str) -> bool {
    match l.days.get_mut(key) {
        Some(e)
            if !e.acknowledged
                && matches!(e.outcome, Some(CheckinOutcome::NeedsVerification { .. })) =>
        {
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
mod tests {
    use super::*;

    fn key(day: &str) -> BizKey {
        BizKey {
            site: "agentrouter.daily-login".into(),
            account: "42".into(),
            item: "agentrouter.daily-login".into(),
            day: day.into(),
        }
    }

    fn ok() -> CheckinOutcome {
        CheckinOutcome::CheckedIn {
            receipt: "checked_in=true".into(),
        }
    }

    #[test]
    fn claim_then_submit_then_settle() {
        let mut l = Ledger::default();
        let k = key("2026-12-11");
        assert_eq!(claim(&mut l, &k, "t|slot-1", "定时", 1), Permit::Fresh);
        assert_eq!(l.days[&k.key()].phase, Phase::Prepared);

        assert!(mark_submitted(&mut l, &k, "t|slot-1", 2));
        assert_eq!(l.days[&k.key()].phase, Phase::Submitted);

        settle(&mut l, &k, "t|slot-1", &ok(), 3);
        assert_eq!(l.days[&k.key()].phase, Phase::Settled);
        assert_eq!(l.instances["t|slot-1"], ok());
    }

    /// 同一业务日：定时跑过之后，手动再点「执行」不能再次提交。
    #[test]
    fn settled_day_blocks_later_trigger_from_another_instance() {
        let mut l = Ledger::default();
        let k = key("2026-12-11");
        claim(&mut l, &k, "t|slot-1", "定时", 1);
        mark_submitted(&mut l, &k, "t|slot-1", 2);
        settle(&mut l, &k, "t|slot-1", &ok(), 3);

        assert_eq!(
            claim(&mut l, &k, "t|manual-9", "手动", 9),
            Permit::DoneAlready {
                outcome: Some(ok()),
                trigger: "定时".into()
            }
        );
    }

    /// 同一个计划实例只执行一次：补跑、监管重启都不会让同一炮再打一遍。
    #[test]
    fn same_plan_instance_is_not_executed_twice() {
        let mut l = Ledger::default();
        let k = key("2026-12-11");
        claim(&mut l, &k, "t|slot-1", "定时", 1);
        mark_submitted(&mut l, &k, "t|slot-1", 2);
        settle(&mut l, &k, "t|slot-1", &ok(), 3);

        // 换到下一天：业务键变了，但同一个实例键仍然有结论
        let next = key("2026-12-12");
        assert_eq!(
            claim(&mut l, &next, "t|slot-1", "补跑", 4),
            Permit::DoneAlready {
                outcome: Some(ok()),
                trigger: "同一计划实例".into()
            }
        );
        assert!(!l.days.contains_key(&next.key()), "被拒的触发不能留下登记");
    }

    /// 重试走同一个实例键：提交前失败后 release，第二次才能重新占用。
    #[test]
    fn retry_after_pre_submit_failure_can_reclaim_same_instance() {
        let mut l = Ledger::default();
        let k = key("2026-12-11");
        assert_eq!(claim(&mut l, &k, "t|slot-1", "定时", 1), Permit::Fresh);
        release(&mut l, &k, "t|slot-1");
        assert!(l.days.is_empty());
        assert_eq!(claim(&mut l, &k, "t|slot-1", "重试", 2), Permit::Fresh);
    }

    /// 进程在提交之前退出：遗留的 Prepared 可以被任何实例接管。
    #[test]
    fn leftover_prepared_is_taken_over() {
        let mut l = Ledger::default();
        let k = key("2026-12-11");
        claim(&mut l, &k, "t|slot-1", "定时", 1);
        assert_eq!(claim(&mut l, &k, "t|slot-2", "补跑", 2), Permit::Fresh);
        assert_eq!(l.days[&k.key()].instance, "t|slot-2");
    }

    /// 进程在提交之后、拿到回执之前退出：不能重复提交。
    #[test]
    fn leftover_submitted_is_reported_unresolved_not_reclaimed() {
        let mut l = Ledger::default();
        let k = key("2026-12-11");
        claim(&mut l, &k, "t|slot-1", "定时", 7);
        mark_submitted(&mut l, &k, "t|slot-1", 8);
        assert_eq!(
            claim(&mut l, &k, "t|slot-2", "补跑", 9),
            Permit::Unresolved {
                instance: "t|slot-1".into(),
                trigger: "定时".into(),
                at: 8
            }
        );
        // 拒绝之后登记必须原样保留，不能被改成新实例的 Prepared
        assert_eq!(l.days[&k.key()].phase, Phase::Submitted);
        assert_eq!(l.days[&k.key()].instance, "t|slot-1");
    }

    /// release 只能撤销自己的 Prepared：已发出的提交不能被「撤销」成没提交过。
    #[test]
    fn release_cannot_erase_a_submitted_entry() {
        let mut l = Ledger::default();
        let k = key("2026-12-11");
        claim(&mut l, &k, "t|slot-1", "定时", 1);
        mark_submitted(&mut l, &k, "t|slot-1", 2);
        release(&mut l, &k, "t|slot-1");
        assert_eq!(l.days[&k.key()].phase, Phase::Submitted);

        // 别的实例的 Prepared 也不能被误删
        let k2 = key("2026-12-12");
        claim(&mut l, &k2, "t|slot-1", "定时", 1);
        release(&mut l, &k2, "t|other");
        assert!(l.days.contains_key(&k2.key()));
    }

    /// 适配器证明了「动作没有发出去」时，已提交的登记可以作废；
    /// 但只有结论自己声明「不落定业务日」才允许，别的不行。
    #[test]
    fn abort_retires_only_a_non_settling_submission_of_this_instance() {
        let mut l = Ledger::default();
        let k = key("2026-12-11");
        claim(&mut l, &k, "t|slot-1", "定时", 1);
        mark_submitted(&mut l, &k, "t|slot-1", 2);

        // 落定的结论不能走作废：登记原样保留
        abort(&mut l, &k, "t|slot-1", &ok());
        assert_eq!(l.days[&k.key()].phase, Phase::Submitted);
        // 不是这个实例的登记也不能动
        let retryable = CheckinOutcome::Retryable {
            detail: String::new(),
        };
        abort(&mut l, &k, "t|slot-2", &retryable);
        assert_eq!(l.days[&k.key()].phase, Phase::Submitted);

        abort(&mut l, &k, "t|slot-1", &retryable);
        assert!(
            !l.days.contains_key(&k.key()),
            "登录窗口没开出来的那次不该占着这一天"
        );
        // 作废之后当天可以重新执行
        assert_eq!(claim(&mut l, &k, "t|slot-2", "重试", 3), Permit::Fresh);
    }

    /// 登记不属于本实例时不允许推进到 Submitted —— 调用方据此放弃提交。
    #[test]
    fn mark_submitted_rejects_foreign_instance() {
        let mut l = Ledger::default();
        let k = key("2026-12-11");
        claim(&mut l, &k, "t|slot-1", "定时", 1);
        assert!(!mark_submitted(&mut l, &k, "t|slot-2", 2));
        assert!(!mark_submitted(&mut l, &key("2027-01-01"), "t|slot-1", 2));
        assert_eq!(l.days[&k.key()].phase, Phase::Prepared);
    }

    #[test]
    fn reopen_after_status_check_lets_the_day_run_again() {
        // 提交后没回执 -> 回查显示没签成 -> 当天可以再提交一次
        let mut l = Ledger::default();
        let k = key("2026-12-11");
        claim(&mut l, &k, "t|slot-1", "定时", 1);
        mark_submitted(&mut l, &k, "t|slot-1", 2);
        reopen(&mut l, &k);
        assert_eq!(claim(&mut l, &k, "t|slot-2", "重试", 3), Permit::Fresh);
    }

    #[test]
    fn resolve_settles_whichever_instance_submitted() {
        let mut l = Ledger::default();
        let k = key("2026-12-11");
        claim(&mut l, &k, "t|slot-1", "定时", 1);
        mark_submitted(&mut l, &k, "t|slot-1", 2);
        let v = CheckinOutcome::NeedsVerification { detail: "d".into() };
        resolve(&mut l, &k, &v, 3);
        assert_eq!(l.days[&k.key()].phase, Phase::Settled);
        assert_eq!(l.days[&k.key()].trigger, "定时");
        assert_eq!(l.instances["t|slot-1"], v);
    }

    #[test]
    fn open_submissions_and_prepared_are_separable() {
        let mut l = Ledger::default();
        claim(&mut l, &key("2026-12-10"), "a|slot-1", "定时", 1);
        claim(&mut l, &key("2026-12-11"), "b|slot-2", "定时", 1);
        mark_submitted(&mut l, &key("2026-12-11"), "b|slot-2", 2);
        claim(&mut l, &key("2026-12-12"), "c|slot-3", "定时", 1);
        settle(&mut l, &key("2026-12-12"), "c|slot-3", &ok(), 3);

        let open = open_submissions(&l);
        assert_eq!(open.len(), 1, "只有提交后未回执的那一条");
        assert_eq!(open[0].1.instance, "b|slot-2");

        assert_eq!(clear_prepared(&mut l), 1, "只清 Prepared");
        assert_eq!(l.days.len(), 2);
    }

    #[test]
    fn prune_drops_old_days_and_instances_but_keeps_recent() {
        let now = 1_800_000_000;
        let mut l = Ledger::default();
        let old_ts = now - KEEP_SECS - 10;
        let recent_ts = now - 60;
        claim(
            &mut l,
            &key("old"),
            &format!("a|slot-{old_ts}"),
            "定时",
            old_ts,
        );
        claim(
            &mut l,
            &key("new"),
            &format!("b|manual-{recent_ts}"),
            "手动",
            recent_ts,
        );
        settle(
            &mut l,
            &key("new"),
            &format!("b|manual-{recent_ts}"),
            &ok(),
            recent_ts,
        );
        l.instances.insert("c|slot-1".into(), ok());
        prune(&mut l, now);
        assert!(!l.days.contains_key(&key("old").key()));
        assert!(l.days.contains_key(&key("new").key()));
        assert!(!l.instances.contains_key("c|slot-1"));
        assert!(l.instances.contains_key(&format!("b|manual-{recent_ts}")));
    }

    #[test]
    fn save_load_roundtrip_and_garbage_falls_back_to_empty() {
        let dir = std::env::temp_dir().join(format!("timerbox_ledger_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();

        let mut l = Ledger::default();
        let k = key("2026-12-11");
        claim(&mut l, &k, "t|slot-1", "定时", 1);
        mark_submitted(&mut l, &k, "t|slot-1", 2);
        save(&dir, &l).unwrap();
        assert_eq!(load(&dir), l, "重启后读到的登记必须与落盘前一致");

        // 损坏的登记不能让签到永久停摆
        fs::write(data_file(&dir), b"{not json").unwrap();
        assert_eq!(load(&dir), Ledger::default());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn biz_key_roundtrip_through_string() {
        let k = key("2026-12-11");
        let s = k.key();
        assert_eq!(
            parse_biz_key(&s),
            Some((
                "agentrouter.daily-login",
                "42",
                "agentrouter.daily-login",
                "2026-12-11"
            ))
        );
        assert_eq!(parse_biz_key("only|two"), None);
        assert_eq!(
            task_of_instance("agentrouter-checkin|slot-17"),
            Some("agentrouter-checkin")
        );
    }
}
