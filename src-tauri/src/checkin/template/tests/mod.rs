//! 模板层的测试。按「校验 / 动作 / 注册表」分文件，公共夹具放在这里。

mod action;
mod registry_cases;
mod validate;

use crate::checkin::template::{Action, BalanceSpec, SiteTemplate, find, provider};

/// 内置模板：几乎所有用例都从它出发，保证测的是真实注册表里的东西。
pub fn tpl() -> &'static SiteTemplate {
    find("agentrouter.daily-login").expect("内置模板必须存在")
}

/// 越权写法的用例：名字 + 改写模板的一处
pub type Case = (&'static str, Box<dyn Fn(&mut SiteTemplate)>);

/// 一个最小的用户站点：New API 一族的路径，GitHub 登录。
pub fn custom_site() -> SiteTemplate {
    SiteTemplate {
        id: "custom:relay.example".into(),
        version: 1,
        label: "Relay".into(),
        origin: "https://relay.example".into(),
        alt_origins: Vec::new(),
        hosts: vec!["relay.example".into()],
        login_path: "/login".into(),
        self_api: "/api/user/self".into(),
        identity_id: "id".into(),
        identity_name: "display_name".into(),
        logout_api: "/api/user/logout".into(),
        logout_clear_keys: vec!["user".into()],
        action: Action::Relogin {
            receipt_field: "checked_in".into(),
            already_messages: Vec::new(),
            receipt_text: "签到成功".into(),
        },
        methods: vec![provider("github").unwrap()],
        balance: None,
    }
}

/// 造一个余额声明，用于校验用例。
pub fn balance(field: &str, per_unit: u64) -> Option<BalanceSpec> {
    Some(BalanceSpec {
        field: field.into(),
        per_unit,
    })
}
