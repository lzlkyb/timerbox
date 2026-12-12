//! 动作类型与备用域名的行为。

use super::{custom_site, tpl};
use crate::checkin::template::{Action, SiteTemplate, StatusQuery};

#[test]
fn relogin_action_has_no_status_query() {
    // AgentRouter 是否提供独立状态查询尚未实测，没有回查能力就不能靠它兜底
    assert!(tpl().action.status_query().is_none());
}

#[test]
fn click_action_exposes_its_status_query() {
    let t = SiteTemplate {
        action: Action::Click {
            page: "/console".into(),
            button_text: "签到".into(),
            action_api: "/api/checkin".into(),
            receipt_field: "checked_in".into(),
            status: StatusQuery {
                api: "/api/checkin/status".into(),
                done_field: "checked_in".into(),
            },
        },
        ..custom_site()
    };
    let q = t.action.status_query().expect("独立签到要有状态回查");
    assert_eq!(q.api, "/api/checkin/status");
    assert_eq!(q.done_field, "checked_in");
    assert_eq!(Action::CONSENT_GRACE_SECS, 12);
}

/// 备用域名：站点公告里给访问不了原域名的用户的等价入口。
/// 导航守卫对它用与主入口同一套口径 —— 放行它，也只放行它。
#[test]
fn alternate_origins_are_navigable_under_the_same_rules() {
    let t = tpl();
    assert_eq!(t.alt_origins, ["https://ps.air-outer.com"]);
    for url in [
        "https://ps.air-outer.com/login",
        "https://ps.air-outer.com/oauth/github?code=x&state=y",
    ] {
        t.check_nav(url)
            .unwrap_or_else(|e| panic!("{url} 应放行: {e}"));
    }
    for url in [
        "https://ps.air-outer.com.evil.com/login", // 后缀拼接
        "https://sub.ps.air-outer.com/login",      // 未声明的子域
        "http://ps.air-outer.com/login",           // 降级到 http
        "https://ps.air-outer.com:8443/login",     // 非默认端口
    ] {
        assert!(t.check_nav(url).is_err(), "{url} 应被拒绝");
    }
    // 登录提供方仍按主入口的协议与端口放行，备用域名不改变这条口径
    assert!(
        t.check_nav("https://github.com/login/oauth/authorize")
            .is_ok()
    );
    assert!(t.check_nav("http://github.com/login").is_err());
}
