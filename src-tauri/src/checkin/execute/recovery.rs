use super::*;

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
    let tpl = template::resolve(cfg, site)?;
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
        &tpl,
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
            balance: BalanceReading::default(),
            retry_after: None,
        },
    })
}

/// 启动核实得出结论之后怎么落登记，并返回要写进运行记录与通知的结论。
///
/// 「回查说没签成」时**重新打开这一天**，而不是落定成「待确认」：落定之后，
/// 手动执行会被去重跳过，「可手动执行一次」就是一句空话；执行路径上同样的回查
/// 结论本来就会重开（见 [`execute`]）。重开是安全的 —— 前提是回查过站点状态。
pub(super) fn conclude_recovery(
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

pub(super) fn persist(data_dir: &Path, ledger: &ledger::Ledger) {
    if let Err(e) = ledger::save(data_dir, ledger) {
        // 登记写不进去只影响下一次的去重判断；这一次的结论已经在返回值里
        log::warn!("写入签到登记失败: {e}");
    }
}
