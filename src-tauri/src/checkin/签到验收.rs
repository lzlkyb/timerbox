//! 站点健康可以跨账号展示，自动调度资格只能由当前授权的回执累积。
use super::template::{ADAPTER_VERSION, SiteTemplate};
use crate::config::{AUTH_OK, AppConfig, SiteConnection, TaskConfig};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verification {
    scope: Vec<u8>,
    first_day: String,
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
    record_session(conn, tpl, day, session);
}

pub(crate) fn record_session(
    conn: &mut SiteConnection,
    tpl: &SiteTemplate,
    day: &str,
    session: &str,
) {
    let key = scope(conn, tpl);
    let v = &mut conn.verification;
    if v.scope != key {
        *v = Verification {
            scope: key,
            first_day: day.into(),
            first_session: session.into(),
            verified_day: None,
        };
    } else if v.verified_day.is_none() && v.first_session != session && day > v.first_day.as_str() {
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
            || tpl.assisted()
            || (conn.verification.verified_day.is_some()
                && conn.verification.scope == scope(conn, &tpl)))
}
