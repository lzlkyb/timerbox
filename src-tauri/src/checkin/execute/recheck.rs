use super::*;
use crate::config::TaskSpec;
use crate::run_log;

/// 只读回查的结果：`status` 给前端分流，`detail` 是给人看的一句话。
#[derive(Debug, Clone, serde::Serialize)]
pub struct CheckinRecheck {
    /// `already-checked-in` / `not-checked-in` / `unavailable` / `needs-auth`
    pub status: String,
    pub detail: String,
}

impl CheckinRecheck {
    pub(crate) fn new(status: &str, detail: impl Into<String>) -> Self {
        Self {
            status: status.to_string(),
            detail: detail.into(),
        }
    }
}

fn task_for(
    cfg: &AppConfig,
    conn_id: &str,
    instance: &str,
    tpl: &SiteTemplate,
) -> (String, String) {
    if let Some(t) = cfg.tasks.iter().find(
        |t| matches!(&t.spec, TaskSpec::SiteCheckin { connection, .. } if connection == conn_id),
    ) {
        return (t.id.clone(), t.name.clone());
    }
    let id = ledger::task_of_instance(instance).unwrap_or_default();
    let name = cfg
        .tasks
        .iter()
        .find(|t| t.id == id)
        .map(|t| t.name.clone())
        .unwrap_or_else(|| tpl.label.clone());
    (id.to_string(), name)
}

/// 对一条「待核实 / 待确认」的**站点签到**做一次只读回查。
///
/// 只查站点当前状态，不点签到、不登录、不提交；查到今天已签到就把这一天的
/// 结论改成「已签到」并补一条「重新核对」日志。查不到或查不了时只回一句说明，
/// 账本不动 —— 没有拿到正面证据之前，那一次提交仍然按待核对处理。
pub fn recheck_site(
    data_dir: &Path,
    cfg: &AppConfig,
    key: &str,
    now: DateTime<Local>,
) -> Result<CheckinRecheck, String> {
    let (site, account, _item, day) = ledger::parse_biz_key(key).ok_or("核对项格式不正确")?;
    let tpl = template::resolve(cfg, site).ok_or("找不到这个站点的签到模板")?;
    let conn = cfg
        .site_connections
        .iter()
        .find(|c| c.template == tpl.id && c.account_id == account)
        .ok_or("找不到对应的站点授权，可能已经解除")?;
    let mut l = ledger::load(data_dir);
    let entry = l.days.get(key).cloned().ok_or("这条签到记录已经不存在了")?;
    if !ledger::is_pending(entry.outcome.as_ref()) {
        return Err("这条签到结果已经有结论了，无需再核对".into());
    }
    let today = now.format("%Y-%m-%d").to_string();
    if day != today {
        // 状态接口只能回答「今天」，回查历史日没有意义
        return Ok(CheckinRecheck::new(
            "unavailable",
            format!(
                "只能回查今天的签到状态（这条是 {day}），请直接打开 {} 确认",
                tpl.label
            ),
        ));
    }
    let input = RunInput {
        tpl: &tpl,
        conn,
        profile_dir: browser::profile_dir(data_dir, &conn.id),
        headless: !browser::headed_override(),
        button_timeout: adapter::e2e_button_timeout(),
    };
    let mut browser = Browser::open(&adapter::launch_options(&input))
        .map_err(|_| "无法启动浏览器回查，请稍后再试".to_string())?;
    let verdict = adapter::verify_status(&mut browser, &input);
    browser.close();
    match verdict {
        StatusVerdict::CheckedIn { evidence } => {
            let outcome = CheckinOutcome::AlreadyCheckedIn {
                evidence: format!("重新核对：{evidence}"),
            };
            let biz = BizKey {
                site: tpl.id.clone(),
                account: conn.account_id.clone(),
                item: tpl.id.clone(),
                day: day.to_string(),
            };
            ledger::resolve(&mut l, &biz, &outcome, now.timestamp());
            persist(data_dir, &l);
            let (task_id, task_name) = task_for(cfg, &conn.id, &entry.instance, &tpl);
            let result = CheckinResult {
                site: tpl.label.clone(),
                template_id: tpl.id.clone(),
                template_version: tpl.version,
                adapter_version: ADAPTER_VERSION.to_string(),
                login_method: conn.login_method.clone(),
                account: conn.account_label.clone(),
                business_day: day.to_string(),
                outcome,
                elapsed_ms: 0,
                balance: BalanceReading::default(),
                receipt_account_key: None,
                retry_after: None,
            };
            if let Err(e) = run_log::append(
                data_dir,
                run_log::make_checkin_record(&task_id, &task_name, "重新核对", &result),
            ) {
                log::warn!("写入重新核对记录失败: {e}");
            }
            Ok(CheckinRecheck::new(
                "already-checked-in",
                "回查确认今天已签到，已记为已签到",
            ))
        }
        StatusVerdict::NotCheckedIn => Ok(CheckinRecheck::new(
            "not-checked-in",
            "站点显示今天还没签到。为免重复提交，自动任务不会再发一次，请到站点手动签到",
        )),
        StatusVerdict::Unavailable { detail, auth_lost } => {
            if auth_lost {
                Ok(CheckinRecheck::new(
                    "needs-auth",
                    format!("回查失败：{detail}；请重新登录这个站点账号"),
                ))
            } else {
                Ok(CheckinRecheck::new(
                    "unavailable",
                    format!("回查失败：{detail}"),
                ))
            }
        }
    }
}
