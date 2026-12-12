//! 内置的登录提供方目录。
//!
//! 用户添加的站点只能从这里挑登录方式；提供方的规则（哪些页面需要人工处理、
//! 哪一页是授权确认）一律以这里为准 —— 配置里带来的同名规则会被换成目录里的
//! 版本。要接一种新的提供方，就在这里加一条，并让用它的站点经过真实验收。
//!
//! `callback_api` 是 New API 一族回调接口的约定：`/api/oauth/<提供方>`。

use super::{ConsentRule, InteractiveRule, LoginMethod};

/// 内置目录里有哪几种登录方式（顺序即界面上的顺序）。
pub fn provider_ids() -> [&'static str; 2] {
    ["github", "linuxdo"]
}

pub fn provider(id: &str) -> Option<LoginMethod> {
    let method = match id {
        "github" => LoginMethod {
            id: "github".into(),
            label: "GitHub".into(),
            button_text: "GitHub".into(),
            callback_api: "/api/oauth/github".into(),
            // GitHub 的登录、二次验证、设备验证都在这些路径上；
            // `/login/oauth/authorize` 是授权入口，不在其中。
            interactive: vec![InteractiveRule {
                host: "github.com".into(),
                paths: vec![
                    "/login".into(),
                    "/session".into(),
                    "/sessions/".into(),
                    "/account_verifications".into(),
                    "/verified-device".into(),
                    "/login/device/".into(),
                    "/password_reset/".into(),
                    "/join".into(),
                ],
            }],
            consent: Some(ConsentRule {
                host: "github.com".into(),
                path: "/login/oauth/authorize".into(),
            }),
            verified: false,
        },
        "linuxdo" => LoginMethod {
            id: "linuxdo".into(),
            label: "Linux DO".into(),
            button_text: "LinuxDO".into(),
            callback_api: "/api/oauth/linuxdo".into(),
            // LinuxDO 的登录可能落到社区主站；是否真的经过这里待实测确认
            interactive: vec![
                InteractiveRule {
                    host: "connect.linux.do".into(),
                    paths: vec!["/login".into(), "/session".into(), "/sessions/".into()],
                },
                InteractiveRule {
                    host: "linux.do".into(),
                    paths: vec!["/login".into(), "/session".into()],
                },
            ],
            consent: Some(ConsentRule {
                host: "connect.linux.do".into(),
                path: "/oauth2/authorize".into(),
            }),
            verified: false,
        },
        _ => return None,
    };
    Some(method)
}
