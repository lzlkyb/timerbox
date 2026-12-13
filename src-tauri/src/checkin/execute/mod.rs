//! 一次签到任务的执行编排：解析授权 → 去重 → 适配器 → 登记 → 结果。
//!
//! 手动「执行」、定时、补跑、失败重试、启动核实都从这里进入，共用同一套
//! 去重与核验规则。返回的 [`CheckinResult`] 是 UI、日志、通知共同消费的那一份。
//!
//! 两条贯穿始终的纪律：
//!
//! - **先登记再提交。** 适配器在发出登录/签到动作之前调用 `before_submit`，
//!   这里把登记推进到 `Submitted` 并落盘。动作发出之后的一切不明都记「待核实」，
//!   不重复提交。
//! - **提交之前失败可以重来，之后不行。** 重试只清掉自己的 `Prepared` 登记；
//!   `Submitted` 的登记只有回查过站点状态之后才会被重新打开。

use crate::checkin::adapter::{self, RunInput, RunObs, RunStep, StatusVerdict};
use crate::checkin::browser::{self, Browser};
use crate::checkin::ledger::{self, BizKey, DayEntry, Permit, PlanRef};
use crate::checkin::result::{BalanceReading, CheckinOutcome, CheckinResult};
use crate::checkin::template::{self, ADAPTER_VERSION, SiteTemplate};
use crate::config::{AppConfig, SiteConnection, TaskConfig};
use crate::scheduler::PlanInstance;
use chrono::{DateTime, Local, TimeZone};
use std::path::Path;
use std::time::Instant;

mod recovery;
mod remind;
mod verdict;

pub use recovery::*;
pub use remind::*;
use verdict::*;

/// 这一次触发是什么。定时、补跑、重试带计划实例；手动触发没有。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Plan(PlanInstance),
    Manual,
}

pub fn run(
    cfg: &AppConfig,
    task: &TaskConfig,
    origin: Origin,
    trigger: &str,
    data_dir: &Path,
) -> CheckinResult {
    run_at(cfg, task, origin, trigger, data_dir, Local::now())
}

/// [`run`] 的带时钟版本。业务日与实例键都由 `now` 推出，测试用它控制「今天是哪天」。
pub fn run_at(
    cfg: &AppConfig,
    task: &TaskConfig,
    origin: Origin,
    trigger: &str,
    data_dir: &Path,
    now: DateTime<Local>,
) -> CheckinResult {
    let started = Instant::now();
    let (template_id, connection_id) = task.spec.checkin_ref().unwrap_or(("", ""));
    let day = origin_day(origin, now);
    let plan_ref = match origin {
        Origin::Plan(p) => PlanRef::Slot(p.slot_ts),
        Origin::Manual => PlanRef::Manual(now.timestamp()),
    };
    let instance = ledger::instance_key(&task.id, plan_ref);

    let Some(tpl) = template::resolve(cfg, template_id) else {
        return blank_result(
            template_id,
            &day,
            started,
            CheckinOutcome::SiteRejected {
                detail: format!("找不到签到模板 {template_id}"),
            },
        );
    };
    let Some(conn) = cfg
        .site_connections
        .iter()
        .find(|c| c.id == connection_id)
        .cloned()
    else {
        return blank_result(
            &tpl.label,
            &day,
            started,
            CheckinOutcome::NeedsAuth {
                reason: format!("还没有绑定 {} 的站点账号", tpl.label),
            },
        );
    };

    let biz = biz_key(&tpl, &conn, &day);
    let done = execute(
        &tpl,
        &conn,
        &biz,
        &instance,
        trigger,
        data_dir,
        now.timestamp(),
    );
    CheckinResult {
        site: tpl.label.clone(),
        template_id: tpl.id.clone(),
        template_version: tpl.version,
        adapter_version: ADAPTER_VERSION.to_string(),
        login_method: conn.login_method.clone(),
        account: conn.account_label.clone(),
        business_day: day,
        outcome: done.outcome,
        elapsed_ms: started.elapsed().as_millis() as u64,
        balance: done.obs.balance,
        retry_after: done.obs.retry_after,
    }
}

/// 模板或授权还解析不出来时的结果：没有账号可显示，只有结论。
fn blank_result(site: &str, day: &str, started: Instant, outcome: CheckinOutcome) -> CheckinResult {
    CheckinResult {
        site: site.to_string(),
        template_id: String::new(),
        template_version: 0,
        adapter_version: ADAPTER_VERSION.to_string(),
        login_method: String::new(),
        account: String::new(),
        business_day: day.to_string(),
        outcome,
        elapsed_ms: started.elapsed().as_millis() as u64,
        balance: BalanceReading::default(),
        retry_after: None,
    }
}

pub fn biz_key(tpl: &SiteTemplate, conn: &SiteConnection, day: &str) -> BizKey {
    BizKey {
        site: tpl.id.clone(),
        account: conn.account_id.clone(),
        // 一个模板就是一个签到项
        item: tpl.id.clone(),
        day: day.to_string(),
    }
}

/// 一次执行交回的东西：核验结论，加上适配器顺带读到的余额与限流间隔。
struct Executed {
    outcome: CheckinOutcome,
    obs: RunObs,
}

impl Executed {
    /// 没有跑适配器、也就没有附带读数的结论。
    fn bare(outcome: CheckinOutcome) -> Self {
        Self {
            outcome,
            obs: RunObs::default(),
        }
    }
}

fn execute(
    tpl: &SiteTemplate,
    conn: &SiteConnection,
    biz: &BizKey,
    instance: &str,
    trigger: &str,
    data_dir: &Path,
    now_ts: i64,
) -> Executed {
    let mut ledger = ledger::load(data_dir);
    ledger::prune(&mut ledger, now_ts);
    let today = day_of(now_ts);

    let mut permit = ledger::claim(&mut ledger, biz, instance, trigger, now_ts);
    if let Permit::Unresolved { .. } = permit
        && let Some(entry) = ledger.days.get(&biz.key()).cloned()
    {
        match verify_unresolved(tpl, conn, biz, &entry, &today, data_dir) {
            UnresolvedVerdict::Settled(outcome) => {
                ledger::resolve(&mut ledger, biz, &outcome, now_ts);
                persist(data_dir, &ledger);
                return Executed::bare(outcome);
            }
            UnresolvedVerdict::NotCheckedIn => {
                ledger::reopen(&mut ledger, biz);
                permit = ledger::claim(&mut ledger, biz, instance, trigger, now_ts);
            }
        }
    }

    let mut obs = RunObs::default();
    let outcome = match permit {
        Permit::DoneAlready { outcome, trigger } => CheckinOutcome::Skipped {
            reason: skip_reason(outcome.as_ref(), &trigger),
        },
        Permit::Unresolved { .. } => CheckinOutcome::NeedsVerification {
            detail: "上一次提交没有回执，本次没有重复提交".into(),
        },
        Permit::Fresh => {
            let input = RunInput {
                tpl,
                conn,
                profile_dir: browser::profile_dir(data_dir, &conn.id),
                headless: !browser::headed_override(),
                button_timeout: adapter::e2e_button_timeout(),
            };
            let (outcome, submitted) = submit(
                &input,
                &mut ledger,
                biz,
                instance,
                now_ts,
                data_dir,
                &mut obs,
            );
            if outcome.settles_day() {
                // 有确定的结论就落定业务日，不管提交过没有：提交之前回查得出的
                // 「已签到」「需要重新授权」同样是这一天的结论，之后的触发应当跳过。
                ledger::settle(&mut ledger, biz, instance, &outcome, now_ts);
            } else if submitted {
                // 登记已经落盘，适配器却给出了确定的「没做成、可以重来」：
                // 它已证明站点那边什么都没留下，这条登记不该继续占着业务日。
                ledger::abort(&mut ledger, biz, instance, &outcome);
            } else {
                ledger::release(&mut ledger, biz, instance);
            }
            outcome
        }
    };
    persist(data_dir, &ledger);
    Executed { outcome, obs }
}

/// 跑适配器。返回（结论，动作是否已经发出）。
fn submit(
    input: &RunInput,
    ledger: &mut ledger::Ledger,
    biz: &BizKey,
    instance: &str,
    now_ts: i64,
    data_dir: &Path,
    obs: &mut RunObs,
) -> (CheckinOutcome, bool) {
    let mut submitted = false;
    let outcome = {
        // 动作发出之前先落盘：写不下去就不发。写反了会出现「站点已经签了、
        // 本机还以为没提交」，重启后再登录一次。
        let mut before_submit = || -> Result<(), String> {
            if !ledger::mark_submitted(ledger, biz, instance, now_ts) {
                return Err("登记不属于本次执行".into());
            }
            ledger::save(data_dir, ledger).map_err(|e| e.to_string())?;
            submitted = true;
            Ok(())
        };
        match adapter::run(input, &mut before_submit, obs) {
            RunStep::Done(o) => o,
            RunStep::Unknown { detail } => resolve_unknown(input, detail),
        }
    };
    (outcome, submitted)
}

enum UnresolvedVerdict {
    Settled(CheckinOutcome),
    NotCheckedIn,
}

#[cfg(test)]
mod tests;
