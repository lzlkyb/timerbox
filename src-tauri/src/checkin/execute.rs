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

use crate::checkin::adapter::{self, RunInput, RunStep, StatusVerdict};
use crate::checkin::browser::{self, Browser};
use crate::checkin::ledger::{self, BizKey, DayEntry, Permit, PlanRef};
use crate::checkin::result::{CheckinOutcome, CheckinResult};
use crate::checkin::template::{self, ADAPTER_VERSION, SiteTemplate};
use crate::config::{AppConfig, SiteConnection, TaskConfig};
use crate::scheduler::PlanInstance;
use chrono::{DateTime, Local, TimeZone};
use std::path::Path;
use std::time::Instant;

/// 这一次触发是什么。定时、补跑、重试带计划实例；手动触发没有。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Plan(PlanInstance),
    Manual,
}

/// 一条「提交后没有回执」的登记，等启动恢复来处理。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recovery {
    pub biz_key: String,
    pub instance: String,
    pub trigger: String,
    pub updated_at: i64,
}

/// 启动核实的结果，用来补写运行记录和通知。
#[derive(Debug, Clone)]
pub struct RecoveryResult {
    pub task_id: String,
    pub result: CheckinResult,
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

    let Some(tpl) = template::find(template_id) else {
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

    let biz = biz_key(tpl, &conn, &day);
    let outcome = execute(
        tpl,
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
        outcome,
        elapsed_ms: started.elapsed().as_millis() as u64,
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

fn execute(
    tpl: &'static SiteTemplate,
    conn: &SiteConnection,
    biz: &BizKey,
    instance: &str,
    trigger: &str,
    data_dir: &Path,
    now_ts: i64,
) -> CheckinOutcome {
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
                return outcome;
            }
            UnresolvedVerdict::NotCheckedIn => {
                ledger::reopen(&mut ledger, biz);
                permit = ledger::claim(&mut ledger, biz, instance, trigger, now_ts);
            }
        }
    }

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
            };
            let (outcome, submitted) = submit(&input, &mut ledger, biz, instance, now_ts, data_dir);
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
    outcome
}

/// 跑适配器。返回（结论，动作是否已经发出）。
fn submit(
    input: &RunInput,
    ledger: &mut ledger::Ledger,
    biz: &BizKey,
    instance: &str,
    now_ts: i64,
    data_dir: &Path,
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
        match adapter::run(input, &mut before_submit) {
            RunStep::Done(o) => o,
            RunStep::Unknown { detail } => resolve_unknown(input, detail),
        }
    };
    (outcome, submitted)
}

/// 动作已发出但没有回执。有回查能力就先回查，查不到才标「待核实」。
fn resolve_unknown(input: &RunInput, detail: String) -> CheckinOutcome {
    if input.tpl.action.status_query().is_none() {
        return CheckinOutcome::NeedsVerification {
            detail: format!("{detail}；登录已经发出，本次不会重复提交，请到站点核对"),
        };
    }
    let Ok(mut browser) = Browser::open(&adapter::launch_options(input)) else {
        return CheckinOutcome::NeedsVerification {
            detail: format!("{detail}；无法启动浏览器回查"),
        };
    };
    let verdict = adapter::verify_status(&mut browser, input);
    browser.close();
    unknown_after_status(detail, verdict)
}

/// 把状态回查的结论换算成签到结论（用在「动作已发出但没有回执」之后）。
fn unknown_after_status(detail: String, verdict: StatusVerdict) -> CheckinOutcome {
    match verdict {
        StatusVerdict::CheckedIn { evidence } => CheckinOutcome::CheckedIn { receipt: evidence },
        // 回查说没签成，说明那次提交没有生效：可以安全重做
        StatusVerdict::NotCheckedIn => CheckinOutcome::Retryable {
            detail: format!("{detail}；状态回查显示尚未签到，稍后重试"),
        },
        StatusVerdict::Unavailable {
            detail: d,
            auth_lost: true,
        } => CheckinOutcome::NeedsAuth {
            reason: format!("站点登录已失效（{d}）"),
        },
        StatusVerdict::Unavailable { detail: d, .. } => CheckinOutcome::NeedsVerification {
            detail: format!("{detail}；回查失败：{d}"),
        },
    }
}

enum UnresolvedVerdict {
    Settled(CheckinOutcome),
    NotCheckedIn,
}

/// 上一次提交之后进程退出了。状态接口只能回答「今天」，所以隔了业务日的悬案
/// 没法靠它了结，直接标「待核实」。
fn verify_unresolved(
    tpl: &'static SiteTemplate,
    conn: &SiteConnection,
    biz: &BizKey,
    entry: &DayEntry,
    today: &str,
    data_dir: &Path,
) -> UnresolvedVerdict {
    let pending = format!(
        "{}的登录已提交但没有拿到回执，未重复提交，请到站点核对",
        entry.trigger
    );
    if tpl.action.status_query().is_none() || biz.day != today {
        return UnresolvedVerdict::Settled(CheckinOutcome::NeedsVerification { detail: pending });
    }
    let input = RunInput {
        tpl,
        conn,
        profile_dir: browser::profile_dir(data_dir, &conn.id),
        headless: !browser::headed_override(),
    };
    let Ok(mut browser) = Browser::open(&adapter::launch_options(&input)) else {
        return UnresolvedVerdict::Settled(CheckinOutcome::NeedsVerification {
            detail: format!("{pending}；无法启动浏览器回查"),
        });
    };
    let verdict = adapter::verify_status(&mut browser, &input);
    browser.close();
    match verdict {
        StatusVerdict::NotCheckedIn => UnresolvedVerdict::NotCheckedIn,
        other => UnresolvedVerdict::Settled(unknown_after_status(pending, other)),
    }
}

/// 登记里「同一个计划实例」这一标记的文字。与 [`ledger::claim`] 保持一致。
const SAME_INSTANCE: &str = "同一计划实例";

fn skip_reason(outcome: Option<&CheckinOutcome>, trigger: &str) -> String {
    match (outcome.map(|o| o.label()), trigger) {
        // 首次绑定写下的登记没有触发方式
        (Some(label), "") => format!("今天已处理过（{label}），不重复提交"),
        (Some(label), trigger) if trigger == SAME_INSTANCE => {
            format!("同一个计划实例已经执行过（{label}），不重复提交")
        }
        (Some(label), trigger) => {
            format!("今天已处理过（{trigger}：{label}），不重复提交")
        }
        (None, trigger) => format!("同一个计划实例已经执行过（{trigger}）"),
    }
}

/// 首次绑定（或重新授权）那次登录的结果写入登记。绑定本身是一次登录，
/// 拿到回执的话当天就不该再自动重登一次。
pub fn record_binding(
    data_dir: &Path,
    tpl: &SiteTemplate,
    conn: &SiteConnection,
    receipt: &CheckinOutcome,
    now: DateTime<Local>,
) {
    let now_ts = now.timestamp();
    let day = now.format("%Y-%m-%d").to_string();
    let mut l = ledger::load(data_dir);
    let biz = biz_key(tpl, conn, &day);
    // 实例键沿用 manual-<时间戳> 的形状，过期清理时能按时间戳回收
    let instance = format!("bind|{}|{}", conn.id, PlanRef::Manual(now_ts).id());
    ledger::settle(&mut l, &biz, &instance, receipt, now_ts);
    persist(data_dir, &l);
}

/// 启动时整理登记：清掉从未发出的 `Prepared`，列出提交后没有回执的登记。
pub fn recover(data_dir: &Path, now: DateTime<Local>) -> Vec<Recovery> {
    let mut l = ledger::load(data_dir);
    let cleared = ledger::clear_prepared(&mut l);
    ledger::prune(&mut l, now.timestamp());
    let open = ledger::open_submissions(&l);
    if cleared > 0 || !open.is_empty() {
        persist(data_dir, &l);
    }
    open.into_iter()
        .map(|(biz_key, e)| Recovery {
            biz_key,
            instance: e.instance,
            trigger: e.trigger,
            updated_at: e.updated_at,
        })
        .collect()
}

/// 处理一条悬案，返回要补写进运行记录的结果。模板或授权已不存在时返回 `None`
/// （对应的登记会在过期后被清理）。
pub fn resolve_recovery(
    cfg: &AppConfig,
    data_dir: &Path,
    rec: &Recovery,
    now: DateTime<Local>,
) -> Option<RecoveryResult> {
    let started = Instant::now();
    let (site, account, _item, day) = ledger::parse_biz_key(&rec.biz_key)?;
    let tpl = template::find(site)?;
    let conn = cfg
        .site_connections
        .iter()
        .find(|c| c.template == tpl.id && c.account_id == account)?;
    let task_id = ledger::task_of_instance(&rec.instance)
        .unwrap_or_default()
        .to_string();
    let biz = BizKey {
        site: tpl.id.clone(),
        account: conn.account_id.clone(),
        item: tpl.id.clone(),
        day: day.to_string(),
    };
    let now_ts = now.timestamp();
    let entry = DayEntry {
        phase: ledger::Phase::Submitted,
        instance: rec.instance.clone(),
        trigger: rec.trigger.clone(),
        outcome: None,
        updated_at: rec.updated_at,
        acknowledged: false,
    };
    let verdict = verify_unresolved(
        tpl,
        conn,
        &biz,
        &entry,
        &now.format("%Y-%m-%d").to_string(),
        data_dir,
    );
    let mut l = ledger::load(data_dir);
    let outcome = conclude_recovery(&mut l, &biz, verdict, &rec.trigger, now_ts);
    persist(data_dir, &l);
    Some(RecoveryResult {
        task_id,
        result: CheckinResult {
            site: tpl.label.clone(),
            template_id: tpl.id.clone(),
            template_version: tpl.version,
            adapter_version: ADAPTER_VERSION.to_string(),
            login_method: conn.login_method.clone(),
            account: conn.account_label.clone(),
            business_day: day.to_string(),
            outcome,
            elapsed_ms: started.elapsed().as_millis() as u64,
        },
    })
}

/// 启动核实得出结论之后怎么落登记，并返回要写进运行记录与通知的结论。
///
/// 「回查说没签成」时**重新打开这一天**，而不是落定成「待确认」：落定之后，
/// 手动执行会被去重跳过，「可手动执行一次」就是一句空话；执行路径上同样的回查
/// 结论本来就会重开（见 [`execute`]）。重开是安全的 —— 前提是回查过站点状态。
fn conclude_recovery(
    l: &mut ledger::Ledger,
    biz: &BizKey,
    verdict: UnresolvedVerdict,
    trigger: &str,
    now_ts: i64,
) -> CheckinOutcome {
    match verdict {
        UnresolvedVerdict::Settled(outcome) => {
            ledger::resolve(l, biz, &outcome, now_ts);
            outcome
        }
        UnresolvedVerdict::NotCheckedIn => {
            ledger::reopen(l, biz);
            CheckinOutcome::Unconfirmed {
                detail: format!(
                    "{trigger}的登录未生效（回查显示当天未签到），可以手动执行，或等下一个时间点自动签到"
                ),
            }
        }
    }
}

fn persist(data_dir: &Path, ledger: &ledger::Ledger) {
    if let Err(e) = ledger::save(data_dir, ledger) {
        // 登记写不进去只影响下一次的去重判断；这一次的结论已经在返回值里
        log::warn!("写入签到登记失败: {e}");
    }
}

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
const UNVERIFIED_REMIND_SECS: i64 = 7 * 24 * 3600;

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
            let tpl = template::find(&site)?;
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

fn day_of(ts: i64) -> String {
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|d| d.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

/// 业务日取**计划时刻**所在的日子，而不是实际触发的时刻。
/// 23:59 的计划在 00:01 才跑到时，它仍然算前一天的那一次。
fn origin_day(origin: Origin, now: DateTime<Local>) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checkin::ledger::Phase;

    fn tmp() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("timerbox_exec_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn conn(id: &str, account: &str) -> SiteConnection {
        SiteConnection {
            id: id.into(),
            template: "agentrouter.daily-login".into(),
            login_method: "github".into(),
            account_id: account.into(),
            account_label: "ghi***jklm".into(),
            auth_state: crate::config::AUTH_OK.into(),
            user_agent: String::new(),
            ua_ch: None,
            bound_at: 0,
            paused_tasks: Vec::new(),
        }
    }

    fn task(template: &str, connection: &str) -> TaskConfig {
        TaskConfig {
            id: "site-checkin".into(),
            name: "AgentRouter 签到".into(),
            enabled: true,
            schedule: crate::config::Schedule::default(),
            spec: crate::config::TaskSpec::SiteCheckin {
                template: template.into(),
                connection: connection.into(),
            },
        }
    }

    fn at(s: &str) -> DateTime<Local> {
        let naive = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").unwrap();
        Local.from_local_datetime(&naive).earliest().unwrap()
    }

    fn slot(s: &str) -> Origin {
        Origin::Plan(PlanInstance {
            slot_ts: at(s).timestamp(),
        })
    }

    fn checked_in() -> CheckinOutcome {
        CheckinOutcome::CheckedIn {
            receipt: "checked_in=true".into(),
        }
    }

    fn agentrouter() -> &'static SiteTemplate {
        template::find("agentrouter.daily-login").unwrap()
    }

    fn cfg_with(c: SiteConnection) -> AppConfig {
        AppConfig {
            site_connections: vec![c],
            ..Default::default()
        }
    }

    // 下面的用例都不需要浏览器：它们在启动浏览器之前就有了结论。

    #[test]
    fn unknown_template_is_rejected() {
        let dir = tmp();
        let r = run_at(
            &AppConfig::default(),
            &task("no.such.template", "c"),
            Origin::Manual,
            "手动",
            &dir,
            at("2026-12-11 09:00:00"),
        );
        assert!(matches!(r.outcome, CheckinOutcome::SiteRejected { .. }));
        assert!(!r.outcome.is_retryable());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 授权被解绑后，依赖它的任务进入待授权：暂停任务并通知，不重试。
    #[test]
    fn missing_connection_pauses_the_task() {
        let dir = tmp();
        let r = run_at(
            &AppConfig::default(),
            &task("agentrouter.daily-login", "gone"),
            Origin::Manual,
            "定时",
            &dir,
            at("2026-12-11 09:00:00"),
        );
        assert!(r.outcome.pauses_task());
        assert!(r.outcome.is_failure());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 首次绑定就拿到当天的回执：同一天之后的自动重登跳过，不重复登录。
    #[test]
    fn binding_receipt_dedups_the_scheduled_run_of_that_day() {
        let dir = tmp();
        let c = conn("c1", "42");
        let cfg = cfg_with(c.clone());
        record_binding(
            &dir,
            agentrouter(),
            &c,
            &checked_in(),
            at("2026-12-11 08:40:00"),
        );

        // run_at 会重新从磁盘读登记，等价于一次进程重启
        let r = run_at(
            &cfg,
            &task("agentrouter.daily-login", "c1"),
            slot("2026-12-11 09:00:00"),
            "定时",
            &dir,
            at("2026-12-11 09:00:00"),
        );
        assert!(
            matches!(r.outcome, CheckinOutcome::Skipped { .. }),
            "绑定已拿到回执，却得到 {}",
            r.outcome.label()
        );
        // 第二天是新的业务日，不受影响
        let next = run_at(
            &cfg,
            &task("agentrouter.daily-login", "c1"),
            slot("2026-12-12 09:00:00"),
            "定时",
            &dir,
            at("2026-12-12 09:00:00"),
        );
        assert_ne!(next.business_day, r.business_day);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 定时与手动重叠：定时跑过之后，手动再点「执行」不会再次提交。
    #[test]
    fn manual_run_after_scheduled_success_is_skipped() {
        let dir = tmp();
        let c = conn("c1", "42");
        let now = at("2026-12-11 09:00:00").timestamp();
        let mut l = ledger::Ledger::default();
        let biz = biz_key(agentrouter(), &c, "2026-12-11");
        ledger::settle(
            &mut l,
            &biz,
            &format!("site-checkin|slot-{now}"),
            &checked_in(),
            now,
        );
        ledger::save(&dir, &l).unwrap();

        let r = run_at(
            &cfg_with(c),
            &task("agentrouter.daily-login", "c1"),
            Origin::Manual,
            "手动",
            &dir,
            at("2026-12-11 10:00:00"),
        );
        match &r.outcome {
            CheckinOutcome::Skipped { reason } => {
                assert!(reason.contains("不重复提交"), "{reason}")
            }
            other => panic!("应跳过，得到 {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 重启恢复：提交之后进程退出。没有状态回查能力的站点标「待核实」，
    /// 之后的触发都不再提交。
    #[test]
    fn leftover_submission_is_not_resubmitted_on_a_later_trigger() {
        let dir = tmp();
        let c = conn("c1", "42");
        // 上一次运行在 Submitted 阶段崩溃
        let now = at("2026-12-11 09:00:00").timestamp();
        let mut l = ledger::Ledger::default();
        let biz = biz_key(agentrouter(), &c, "2026-12-11");
        ledger::claim(
            &mut l,
            &biz,
            &format!("site-checkin|slot-{now}"),
            "定时",
            now,
        );
        assert!(ledger::mark_submitted(
            &mut l,
            &biz,
            &format!("site-checkin|slot-{now}"),
            now
        ));
        ledger::save(&dir, &l).unwrap();

        let r = run_at(
            &cfg_with(c),
            &task("agentrouter.daily-login", "c1"),
            Origin::Manual,
            "手动",
            &dir,
            at("2026-12-11 10:00:00"),
        );
        assert!(
            matches!(r.outcome, CheckinOutcome::NeedsVerification { .. }),
            "得到 {}",
            r.outcome.label()
        );
        assert!(r.outcome.settles_day());

        let again = run_at(
            &cfg_with(conn("c1", "42")),
            &task("agentrouter.daily-login", "c1"),
            Origin::Manual,
            "手动",
            &dir,
            at("2026-12-11 11:00:00"),
        );
        assert!(matches!(again.outcome, CheckinOutcome::Skipped { .. }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_recovery_lists_unanswered_submissions_and_clears_prepared() {
        let dir = tmp();
        let now = at("2026-12-11 09:00:00").timestamp();
        let tpl = agentrouter();
        let mut l = ledger::Ledger::default();
        let submitted = biz_key(tpl, &conn("c1", "42"), "2026-12-11");
        ledger::claim(&mut l, &submitted, &format!("t|slot-{now}"), "定时", now);
        assert!(ledger::mark_submitted(
            &mut l,
            &submitted,
            &format!("t|slot-{now}"),
            now
        ));
        let prepared = biz_key(tpl, &conn("c2", "43"), "2026-12-11");
        ledger::claim(&mut l, &prepared, &format!("t2|slot-{now}"), "定时", now);
        ledger::save(&dir, &l).unwrap();

        let pending = recover(&dir, at("2026-12-11 12:00:00"));
        assert_eq!(pending.len(), 1, "只有提交后没回执的那一条");
        assert_eq!(pending[0].instance, format!("t|slot-{now}"));
        let after = ledger::load(&dir);
        assert!(
            !after.days.contains_key(&prepared.key()),
            "Prepared 应被清掉"
        );
        assert_eq!(after.days[&submitted.key()].phase, Phase::Submitted);

        let resolved = resolve_recovery(
            &cfg_with(conn("c1", "42")),
            &dir,
            &pending[0],
            at("2026-12-11 12:00:00"),
        )
        .expect("模板与授权都在");
        assert_eq!(resolved.task_id, "t");
        assert!(matches!(
            resolved.result.outcome,
            CheckinOutcome::NeedsVerification { .. }
        ));
        let after = ledger::load(&dir);
        assert_eq!(after.days[&submitted.key()].phase, Phase::Settled);

        // 授权已被解绑的悬案没法核实，留给过期清理
        let mut l = ledger::Ledger::default();
        let orphan = biz_key(tpl, &conn("c9", "99"), "2026-12-11");
        ledger::claim(&mut l, &orphan, &format!("t|slot-{now}"), "定时", now);
        ledger::mark_submitted(&mut l, &orphan, &format!("t|slot-{now}"), now);
        ledger::save(&dir, &l).unwrap();
        let pending = recover(&dir, at("2026-12-11 12:00:00"));
        assert_eq!(pending.len(), 1);
        assert!(
            resolve_recovery(
                &AppConfig::default(),
                &dir,
                &pending[0],
                at("2026-12-11 12:00:00")
            )
            .is_none()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn business_day_follows_the_planned_slot_not_the_firing_time() {
        let dir = tmp();
        let cfg = AppConfig::default();
        let late = at("2026-12-12 00:01:00");
        let r = run_at(
            &cfg,
            &task("no.such.template", "c"),
            slot("2026-12-11 23:59:00"),
            "定时",
            &dir,
            late,
        );
        assert_eq!(r.business_day, "2026-12-11");
        let m = run_at(
            &cfg,
            &task("no.such.template", "c"),
            Origin::Manual,
            "手动",
            &dir,
            late,
        );
        assert_eq!(m.business_day, "2026-12-12");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 启动核实里「回查说没签成」要重新打开这一天。曾经是落定成「待确认」：
    /// 落定之后手动执行会被去重跳过，提示里的「可手动执行一次」就是一句空话。
    #[test]
    fn recovery_that_finds_no_checkin_reopens_the_day() {
        let now = at("2026-12-12 09:00:00").timestamp();
        let tpl = agentrouter();
        let c = conn("c1", "42");
        let biz = biz_key(tpl, &c, "2026-12-12");
        let mut l = ledger::Ledger::default();
        // 上一个进程在提交之后退出：登记停在 Submitted
        let crashed = "site-checkin|slot-1";
        assert_eq!(
            ledger::claim(&mut l, &biz, crashed, "定时", now),
            Permit::Fresh
        );
        assert!(ledger::mark_submitted(&mut l, &biz, crashed, now));

        let outcome = conclude_recovery(&mut l, &biz, UnresolvedVerdict::NotCheckedIn, "定时", now);
        assert!(
            matches!(outcome, CheckinOutcome::Unconfirmed { ref detail } if detail.contains("可以手动执行"))
        );
        assert_eq!(
            ledger::claim(&mut l, &biz, "site-checkin|manual-2", "手动", now),
            Permit::Fresh,
            "回查显示未签到时，这一天必须能再次提交"
        );

        // 回查有结论（已签到 / 查不了）则照常落定：之后的触发跳过
        let pending = CheckinOutcome::NeedsVerification {
            detail: "请到站点核对".into(),
        };
        let again = "site-checkin|slot-3";
        assert_eq!(
            ledger::claim(&mut l, &biz, again, "定时", now),
            Permit::Fresh
        );
        assert!(ledger::mark_submitted(&mut l, &biz, again, now));
        let outcome = conclude_recovery(
            &mut l,
            &biz,
            UnresolvedVerdict::Settled(pending.clone()),
            "定时",
            now,
        );
        assert_eq!(outcome, pending);
        assert!(matches!(
            ledger::claim(&mut l, &biz, "site-checkin|manual-4", "手动", now),
            Permit::DoneAlready { .. }
        ));
    }

    /// 「待核实」要一直提醒到用户确认为止；别的结论不进这份清单，
    /// 隔得太久的也不再提醒。
    #[test]
    fn unverified_days_are_reminded_until_the_user_acknowledges_them() {
        let dir = tmp();
        let now = at("2026-12-12 09:00:00");
        let tpl = agentrouter();
        let c = conn("c1", "42");
        let cfg = AppConfig::default();
        let mut l = ledger::Ledger::default();
        let pending = biz_key(tpl, &c, "2026-12-12");
        assert_eq!(
            ledger::claim(
                &mut l,
                &pending,
                "site-checkin|slot-1",
                "定时",
                now.timestamp()
            ),
            Permit::Fresh
        );
        ledger::settle(
            &mut l,
            &pending,
            "site-checkin|slot-1",
            &CheckinOutcome::NeedsVerification {
                detail: "请到站点核对".into(),
            },
            now.timestamp(),
        );
        let fine = biz_key(tpl, &c, "2026-12-11");
        ledger::settle(
            &mut l,
            &fine,
            "site-checkin|slot-0",
            &CheckinOutcome::CheckedIn {
                receipt: "r".into(),
            },
            now.timestamp(),
        );
        ledger::save(&dir, &l).unwrap();

        let listed = unverified(&dir, &cfg, now);
        assert_eq!(listed.len(), 1, "只有「待核实」的那一天进清单");
        assert_eq!(listed[0].key, pending.key());
        assert_eq!(listed[0].site, tpl.label);
        assert_eq!(listed[0].business_day, "2026-12-12");
        assert_eq!(listed[0].trigger, "定时");
        assert!(listed[0].account.is_empty(), "没有授权记录时不编造账号标签");

        // 隔得太久（超过保留期）的不再提醒
        assert!(unverified(&dir, &cfg, now + chrono::Duration::days(8)).is_empty());

        // 确认之后不再提醒；不是「待核实」的登记无从确认
        assert!(acknowledge(&dir, &pending.key()));
        assert!(unverified(&dir, &cfg, now).is_empty());
        assert!(!acknowledge(&dir, &fine.key()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
