//! 站点健康可以跨账号展示，自动调度资格只能由当前授权的回执累积。
use super::template::{ADAPTER_VERSION, SiteTemplate};
use crate::config::{AUTH_OK, AppConfig, SiteConnection, TaskConfig};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

/// 两次证据至少要隔这么久，才认作「独立的第二次成功」。
///
/// 原来只认「进程重启」（比较进程级 UUID）。但 TimerBox 是常驻托盘应用，用户可能
/// 几周不重启，于是那个条件永远不成立、任务永远进不了调度 —— 界面上只显示「等待
/// 站点授权或跨日验证」，没人知道要重启。改成「换进程 **或** 间隔够久」，跨天这个
/// 硬条件不变：同一次运行里连点两次仍然不算数。
const DISTINCT_PROOF_SECS: i64 = 20 * 3600;

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verification {
    scope: Vec<u8>,
    first_day: String,
    /// 首次证据的时刻（Unix 秒）。老配置没有这一项，读出来是 0，下一次跨天证据
    /// 直接成立 —— 正是这些卡着的数据该走的路。
    #[serde(default)]
    first_at: i64,
    first_session: String,
    pub verified_day: Option<String>,
}

fn scope(conn: &SiteConnection, tpl: &SiteTemplate) -> Vec<u8> {
    // 自定义模板可以在版本号不变时更换动作或查询字段。
    let bytes = serde_json::to_vec(&(
        ADAPTER_VERSION,
        tpl,
        &conn.id,
        &conn.account_id,
        &conn.origin,
        &conn.login_method,
    ))
    .expect("可序列化的站点模板");
    Sha256::digest(bytes).to_vec()
}

pub fn invalidate_if_changed(conn: &mut SiteConnection, tpl: &SiteTemplate) {
    if conn.verification.scope != scope(conn, tpl) {
        conn.verification = Verification::default();
    }
}

pub fn record(conn: &mut SiteConnection, tpl: &SiteTemplate, day: &str) {
    static SESSION: OnceLock<String> = OnceLock::new();
    let session = SESSION.get_or_init(|| uuid::Uuid::new_v4().to_string());
    record_at(conn, tpl, day, session, chrono::Utc::now().timestamp());
}

#[cfg(test)]
pub(crate) fn record_session(
    conn: &mut SiteConnection,
    tpl: &SiteTemplate,
    day: &str,
    session: &str,
) {
    record_at(conn, tpl, day, session, chrono::Utc::now().timestamp());
}

pub(crate) fn record_at(
    conn: &mut SiteConnection,
    tpl: &SiteTemplate,
    day: &str,
    session: &str,
    now: i64,
) {
    let key = scope(conn, tpl);
    let v = &mut conn.verification;
    if v.scope != key {
        *v = Verification {
            scope: key,
            first_day: day.into(),
            first_at: now,
            first_session: session.into(),
            verified_day: None,
        };
    } else if v.verified_day.is_none()
        && day > v.first_day.as_str()
        && (v.first_session != session || now.saturating_sub(v.first_at) >= DISTINCT_PROOF_SECS)
    {
        v.verified_day = Some(day.into());
    }
}

pub fn eligible(cfg: &AppConfig, task: &TaskConfig, manual: bool) -> bool {
    let Some((template, connection)) = task.spec.checkin_ref() else {
        return true;
    };
    let Some(conn) = cfg
        .site_connections
        .iter()
        .find(|c| c.id == connection && c.template == template)
    else {
        return false;
    };
    let Some(tpl) = super::template::resolve(cfg, template) else {
        return false;
    };
    conn.auth_state == AUTH_OK
        && !conn.account_id.is_empty()
        && tpl.method(&conn.login_method).is_some()
        && tpl.entry_for(&conn.origin).is_some()
        && (manual
            // AgentRouter 的 GitHub / Linux DO 与站内登录一样：专用浏览器里保存着
            // 登录会话，绑定成功即可按计划自动重登并核对到账流水；授权失效时由执行
            // 结果自动暂停任务并提示重新授权，不再先卡在「待验证」等跨日证据。
            || tpl.agentrouter()
            || tpl.assisted()
            || (conn.verification.verified_day.is_some()
                && conn.verification.scope == scope(conn, &tpl)))
}
