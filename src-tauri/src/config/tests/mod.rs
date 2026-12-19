use super::*;

mod cloud;
mod defaults;
mod load;
mod migrate_v3;
mod retired;
mod sanitize;

/// 走一遍真实的「解密 -> 迁移 -> 反序列化」路径，而不是直接 from_slice，
/// 否则迁移逻辑写得对不对根本测不到。
fn load_from_json(json: &str) -> AppConfig {
    let mut val: serde_json::Value = serde_json::from_str(json).unwrap();
    migrate_legacy(&mut val);
    migrate_v3(&mut val);
    migrate_retired_sites(&mut val);
    serde_json::from_value(val).unwrap()
}

fn checkin_task(template: &str, connection: &str) -> TaskConfig {
    TaskConfig {
        id: "site-checkin".into(),
        name: "AgentRouter 签到".into(),
        enabled: true,
        cloud: false,
        schedule: Schedule::default(),
        spec: TaskSpec::SiteCheckin {
            template: template.into(),
            connection: connection.into(),
        },
    }
}

fn account(user: &str, enabled: bool) -> Account {
    Account {
        id: format!("acc-{user}"),
        user: user.into(),
        password: "pw".into(),
        enabled,
    }
}

fn zepp_task(cloud: bool) -> TaskConfig {
    TaskConfig {
        cloud,
        ..TaskConfig::default_zepp_step()
    }
}

/// 一个用户添加的 New API 站点：独立签到接口 + 状态回查。
fn click_site() -> crate::checkin::template::SiteTemplate {
    crate::checkin::template::test_registry::api_checkin_site("/api/user/checkin")
}

fn click_site_with(status_api: &str) -> crate::checkin::template::SiteTemplate {
    crate::checkin::template::test_registry::api_checkin_site(status_api)
}

fn site_cfg() -> (AppConfig, TaskConfig) {
    let task = checkin_task("custom:relay.example", "c1");
    let cfg = AppConfig {
        site_templates: vec![click_site()],
        tasks: vec![task.clone()],
        ..Default::default()
    };
    (cfg, task)
}
