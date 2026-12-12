//! 注册表：内置条目从 JSON 展开之后，形状、状态与合并顺序都要对。

use super::custom_site;
use crate::checkin::registry;
use crate::checkin::template::{SiteStatus, all};
use crate::config::AppConfig;

/// 清单里至少要有这两个站点，且 id 与协议展开的字段都到位。
#[test]
fn builtin_entries_are_expanded_from_the_json_manifest() {
    let ids: Vec<&str> = all().iter().map(|t| t.id.as_str()).collect();
    assert!(ids.contains(&"agentrouter.daily-login"), "得到 {ids:?}");
    assert!(ids.contains(&"anyrouter.daily-checkin"), "得到 {ids:?}");

    let any = all()
        .iter()
        .find(|t| t.id == "anyrouter.daily-checkin")
        .expect("AnyRouter 条目");
    assert_eq!(any.origin, "https://anyrouter.top");
    // 协议字段由 newapi.v1 补齐，不需要在 JSON 里重复写
    assert_eq!(any.login_path, "/login");
    assert_eq!(any.self_api, "/api/user/self");
    assert_eq!(any.identity_id, "id");
    // 导航白名单由入口与登录提供方推导出来
    assert!(any.hosts.iter().any(|h| h == "anyrouter.top"));
    assert!(any.hosts.iter().any(|h| h == "github.com"));
}

/// 没有实测记录的站点必须是「待验证」，不能因为写在清单里就显得已验证。
#[test]
fn builtin_entries_report_pending_until_measured() {
    for t in all() {
        let m = registry::meta(&t.id).expect("内置条目要有健康度记录");
        assert_eq!(
            m.status,
            SiteStatus::Pending,
            "{} 没有本机实测记录，不能标成已验证",
            t.id
        );
        assert!(m.verified_at.is_none(), "{} 没有实测日期", t.id);
    }
}

#[test]
fn status_labels_are_human_readable() {
    assert_eq!(SiteStatus::Verified.label(), "已验证");
    assert_eq!(SiteStatus::Pending.label(), "待验证");
    assert_eq!(SiteStatus::Stale.label(), "可能已失效");
    assert_eq!(SiteStatus::Broken.label(), "已失效");
}

/// 列表给界面的顺序：内置在前，用户添加的在后，每条都带健康度。
#[test]
fn views_list_builtin_sites_first_then_user_sites() {
    let site = custom_site().customized().expect("用户站点合法");
    let cfg = AppConfig {
        site_templates: vec![site],
        ..Default::default()
    };
    let list = registry::views(&cfg);
    assert_eq!(list.len(), all().len() + 1);
    assert_eq!(list[0].template.id, all()[0].id);
    let last = list.last().unwrap();
    assert_eq!(last.template.id, "custom:relay.example");
    assert_eq!(last.status, SiteStatus::Pending, "用户站点默认待验证");
    assert!(last.verified_at.is_none());
}

/// 清单里的协议必须认识；认不出的不加载，而不是猜一套路径。
#[test]
fn an_unknown_protocol_is_rejected() {
    let entry = serde_json::json!({
        "id": "x.example",
        "label": "X",
        "origin": "https://x.example",
        "methods": ["github"],
        "action": { "relogin": { "receipt_field": "checked_in", "receipt_text": "签到成功" } }
    });
    let source = serde_json::json!({
        "protocol": "no-such-protocol",
        "sites": [entry]
    })
    .to_string();
    // 解析整份清单时坏条目被跳过，其余照常；这里只有一条，所以结果为空
    let parsed = registry::parse_for_test(&source);
    assert!(parsed.is_empty(), "认不出的协议不该展开成模板");
}
