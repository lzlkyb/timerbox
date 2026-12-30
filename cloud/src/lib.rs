//! TimerBox 云端控制面（多租户）。
//!
//! 这里只做三件事：**认人**（租户、会话、邀请）、**存账**（任务镜像、运行记录、
//! 加密凭据、去重账本）、**看板**（网页）。真正跑签到与刷步的执行器在后续里程碑里接进来。
//!
//! 两条硬规矩：
//! - 业务查询只能通过 [`repo::TenantRepo`]，它把租户 id 钉死在每条 SQL 里；
//! - 凭据只以密文进库，每个租户一把派生密钥（[`crypto::Keyring`]）。

pub mod admin;
pub mod audit;
pub mod auth;
pub mod billing;
pub mod billing_appeals;
pub mod billing_claims;
pub mod billing_daily_close;
pub mod billing_ops;
pub mod bjtime;
pub mod config;
pub mod credentials;
pub mod crypto;
#[path = "后台签到.rs"]
pub mod daily;
pub mod db;
pub mod device;
pub mod events;
pub mod executor;
pub mod http;
pub mod install_activity;
mod install_event;
pub mod labels;
pub mod ledger;
pub mod membership;
pub mod membership_achievements;
pub mod membership_downgrade;
pub mod membership_gifts;
pub mod membership_history;
pub mod membership_notify;
pub mod membership_ops;
pub mod membership_referral;
pub mod membership_report;
pub mod membership_shadow;
pub mod membership_suspend;
pub mod minimax_login;
pub mod models;
pub mod modelscope;
pub mod newapi;
pub mod newapi_login;
pub mod notices;
pub mod notify;
pub mod outbound;
pub mod quota;
pub mod rate_limit;
#[path = "执行读数.rs"]
pub mod readings;
pub mod registration;
pub mod repo;
pub mod retention;
pub mod rotation;
pub mod service_incidents;
pub mod settings;
pub mod state;
pub mod trial;
pub mod usage;
pub mod version;
pub mod waf;
pub mod web;
pub mod web_account;
pub mod web_admin;
pub mod web_ai;
pub mod web_billing;
pub mod web_exec;
pub mod web_incident;
pub mod web_notify;
pub mod web_referral;
pub mod web_register;
pub mod workbuddy_login;
pub mod workers;
pub mod xingchi_login;
impl daily::Site {
    pub fn from_kind(kind: &str) -> Option<Self> {
        [
            Self::Workbuddy,
            Self::WorkbuddyAi,
            Self::Xingchi,
            Self::Minimax,
            Self::Modelscope,
            Self::Agentrouter,
            Self::AgentrouterClaim,
        ]
        .into_iter()
        .find(|s| s.kind() == kind)
    }
    pub fn from_credential(kind: &str) -> Option<Self> {
        [
            Self::Workbuddy,
            Self::WorkbuddyAi,
            Self::Xingchi,
            Self::Minimax,
            Self::Modelscope,
            Self::Agentrouter,
            Self::AgentrouterClaim,
        ]
        .into_iter()
        .find(|s| s.credential() == kind)
    }
}
pub mod zepp;

#[cfg(test)]
mod tests {
    use super::*;

    /// 已下线站点（简直了）：站点枚举、kind 与凭据类型都不再认它。
    /// 2026-12-19 实测站点 apex 443 未响应、www 502；下线记录与重新接入的
    /// 前置条件见 `docs/已下线站点.md`。
    #[test]
    fn retired_sites_are_no_longer_recognized() {
        assert_eq!(daily::Site::from_kind("jianzhile-checkin"), None);
        assert_eq!(daily::Site::from_credential("jianzhile-access"), None);
        // 仍在用的站点不受影响
        assert_eq!(
            daily::Site::from_kind("workbuddy-checkin"),
            Some(daily::Site::Workbuddy)
        );
        assert_eq!(
            daily::Site::from_credential("xingchi-access"),
            Some(daily::Site::Xingchi)
        );
    }
}
