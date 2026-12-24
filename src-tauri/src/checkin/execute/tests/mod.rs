use super::*;
use crate::checkin::ledger::Phase;

mod auto;
mod recover;
mod run;
mod waiting;

fn tmp() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("timerbox_exec_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn conn(id: &str, account: &str) -> SiteConnection {
    SiteConnection {
        id: id.into(),
        template: "agentrouter.daily-login".into(),
        origin: String::new(),
        login_method: "github".into(),
        account_id: account.into(),
        account_label: "ghi***jklm".into(),
        auth_state: crate::config::AUTH_OK.into(),
        user_agent: String::new(),
        ua_ch: None,
        bound_at: 0,
        paused_tasks: Vec::new(),
        verification: Default::default(),
    }
}

fn task(template: &str, connection: &str) -> TaskConfig {
    TaskConfig {
        id: "site-checkin".into(),
        name: "AgentRouter 签到".into(),
        enabled: true,
        cloud: false,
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
