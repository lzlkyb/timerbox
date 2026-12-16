//! 凭据导出：把「由云端执行」所需的登录信息交给云端，并在关闭时收回。
//!
//! 云端没有浏览器。刷步要 Zepp 账号密码；站点签到要站点会话（一个 Cookie）。这里负责：
//!
//! - **开启**（[`enable`]）：按任务类型拼出凭据 → 上传 → 上传成功才把任务标成由云端执行。
//!   任何一步失败，配置原样不动。
//! - **关闭**（[`disable`]）：先改回本地执行并推快照，再删掉服务器上的凭据。
//! - 站点会话的导出（[`site_payload`]）：用绑定时那个浏览器配置目录开一次无头浏览器，
//!   确认会话还是绑定账号的，再读出 Cookie。
//!
//! ## 明文只走一条路
//!
//! 站点会话与 Zepp 密码只存在于内存里，从读出来到发给云端之后立即丢弃。这个模块
//! 不把凭据写进日志、错误信息、返回值或文件。AgentRouter 自动领取的站内密码由系统凭据库提供。

use crate::app_state::AppState;
use crate::checkin::adapter::{self, RunInput};
use crate::checkin::browser::{self, Browser};
use crate::checkin::template::{self, Action, SiteTemplate};
use crate::cloud::client::CloudClient;
use crate::cloud::store::{self, CloudState};
use crate::cloud::sync;
use crate::commands::{refresh_tray_title, try_acquire};
use crate::config::{self, Account, AppConfig, SiteConnection, TaskConfig, TaskSpec};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tauri::{AppHandle, Manager};
use url::Url;

mod lifecycle;
mod site;
mod zepp;

pub use lifecycle::*;
pub use site::*;
pub use zepp::*;

/// 站点会话这一类凭据（与云端 `credentials::KIND_NEWAPI` 一致）。
pub const KIND_SITE: &str = "newapi-token";

/// Zepp 账号这一类凭据（与云端 `credentials::KIND_ZEPP` 一致）。
pub const KIND_ZEPP: &str = "zepp-account";

/// Zepp 账号在云端每个用户名下只有一份，主体固定是这个值（与云端 `executor::ZEPP_SUBJECT` 一致）。
pub const ZEPP_SUBJECT: &str = "default";

/// 等站点会话锁最多这么久：一次绑定要等用户最多十分钟，等不到就明说。
const SESSION_LOCK_WAIT: Duration = Duration::from_secs(20);

/// 一份云端凭据的「地址」：用途 + 主体。服务器按这一对找到密文，增删改都认它。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialKey {
    pub kind: &'static str,
    pub subject: String,
}

impl CredentialKey {
    /// 这个任务由云端执行时要用的凭据。与任务此刻是否开着云端执行无关 ——
    /// 关闭之后还要靠它找到留在服务器上的那一份。
    ///
    /// 刷步按账号存：新云端（协议 ≥ 3 且旧凭据已迁移）用任务绑定的账号 ID 作主体；
    /// 旧云端或还没迁移完时继续共用 `default`（旧客户端/旧任务兼容）。
    pub fn of(task: &TaskConfig, st: &CloudState) -> Self {
        match &task.spec {
            TaskSpec::ZeppStep { account_id, .. } => {
                let subject = if st.supports_zepp_accounts() && !account_id.trim().is_empty() {
                    account_id.trim().to_string()
                } else {
                    ZEPP_SUBJECT.into()
                };
                Self {
                    kind: KIND_ZEPP,
                    subject,
                }
            }
            // 与云端执行器同一口径：站点任务的凭据主体就是授权引用
            TaskSpec::SiteCheckin { connection, .. } => Self {
                kind: KIND_SITE,
                subject: connection.clone(),
            },
            TaskSpec::DailyCheckin { site } => Self {
                kind: site.credential(),
                subject: task.id.clone(),
            },
            // 本地提醒没有授权，不能与站点或 Zepp 的凭据共用键。
            TaskSpec::ManualCheckin { .. } => Self {
                kind: config::MANUAL_CHECKIN_ID,
                subject: task.id.clone(),
            },
        }
    }

    /// 还开着云端执行、用的也是这份凭据的任务。
    ///
    /// 凭据是按授权（或按账号）存的，不是按任务：同一个授权下可以有好几个签到任务。
    /// 关掉其中一个就删凭据，其它的会立刻变成「凭据已撤销」。
    fn tasks_using(&self, cfg: &AppConfig, st: &CloudState) -> Vec<String> {
        cfg.tasks
            .iter()
            .filter(|t| t.cloud && Self::of(t, st) == *self)
            .map(|t| t.id.clone())
            .collect()
    }

    /// 云端状态文件里这份凭据的键：用途 + 主体。
    ///
    /// 用于记住「云端手里这份是谁」和「这份上次传失败了」。只由用途与授权引用拼成，
    /// 不含任何账号或密码。
    pub fn slug(&self) -> String {
        format!("{}:{}", self.kind, self.subject)
    }
}

/// 站点入口的主机名。IPv6 字面量带着方括号，去掉再比。
fn host_of(entry: &str) -> String {
    Url::parse(entry)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string()
}

/// 云端要带着会话去访问的两个接口的完整地址。
///
/// Cookie 按地址取：只请求站点首页会漏掉 `Path` 限定在接口前缀下的 Cookie。
fn api_urls(entry: &str, self_path: &str, checkin_path: &str) -> Vec<String> {
    let mut urls = vec![
        format!("{entry}{self_path}"),
        format!("{entry}{checkin_path}"),
    ];
    if urls[0] == urls[1] {
        urls.truncate(1);
    }
    urls
}

/// 从浏览器的 Cookie 表拼出 `Cookie` 请求头的值：只留 `host` 上适用的、没过期的。
///
/// `now` 是 Unix 秒。会话 Cookie 的 `expires` 是 -1（浏览器关掉才失效），云端拿着照常能用；
/// 真有过期时间的，到期就丢掉 —— 带一个过期的过去没有任何用处。域名按 Cookie 的规则比：
/// 主机与 `domain` 相同、或是它的子域都算（前导点只是写法差异，两种写法一样对待）。
/// 同一个 Cookie 被两个地址各带回来一次时只留第一条（浏览器给的顺序是路径最长的在前）。
fn cookie_header(cookies: &[Value], host: &str, now: i64) -> String {
    let host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    let mut seen: Vec<String> = Vec::new();
    cookies
        .iter()
        .filter(|c| applies_to(c, &host, now))
        // (name, domain, path) 三者相同才是同一个 Cookie
        .filter(|c| {
            let key = format!(
                "{}\u{0}{}\u{0}{}",
                text(c, "name"),
                text(c, "domain"),
                text(c, "path")
            );
            if seen.contains(&key) {
                false
            } else {
                seen.push(key);
                true
            }
        })
        .map(|c| format!("{}={}", text(c, "name"), text(c, "value")))
        .collect::<Vec<_>>()
        .join("; ")
}

/// 一个字段的原样文字；不是字符串就当空的。
fn text<'a>(v: &'a Value, field: &str) -> &'a str {
    v[field].as_str().unwrap_or_default()
}

/// 这条 Cookie 此刻会不会随发往 `host` 的请求一起发出去。`host` 已是小写、不带方括号。
fn applies_to(cookie: &Value, host: &str, now: i64) -> bool {
    if text(cookie, "name").is_empty() {
        return false;
    }
    // CDP 给的 expires 是 Unix 秒（浮点），会话 Cookie 为 -1；缺失或读不懂时当会话 Cookie 对待
    if let Some(expires) = cookie["expires"].as_f64()
        && (0.0..=now as f64).contains(&expires)
    {
        return false;
    }
    let domain = text(cookie, "domain")
        .trim_start_matches('.')
        .to_ascii_lowercase();
    !domain.is_empty() && (host == domain || host.ends_with(&format!(".{domain}")))
}

#[cfg(test)]
mod tests;
