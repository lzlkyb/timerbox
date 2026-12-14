//! 端到端测试：真浏览器 + 模拟站点，走与生产完全相同的适配器与编排代码。
//!
//! 依赖本机的 Edge / Chrome（无头运行，不需要桌面会话）。默认不跑，免得常规的
//! `cargo test` 悄悄拉起浏览器；CI 的门禁里显式打开（`.github/workflows/build.yml`）。
//! 本机的启用方式：
//!
//! ```text
//! TIMERBOX_BROWSER_TESTS=1 cargo test checkin::e2e -- --test-threads=1
//! ```
//!
//! 每个用例各自启动一个模拟站点、使用一个全新的浏览器配置目录，互不串扰。
//! 「第二天」靠推进模拟站点的业务日来模拟 —— 适配器眼里没有日历，只有站点。

use super::bind::{BindOptions, BindSuccess, bind};
use super::browser::flow::js_user_agent;
use super::browser::{
    self, Browser, Flow, LaunchOptions, TargetKind, flow::js_find_clickable, main_page,
};
use super::execute::{self, Origin};
use super::ledger::{self, Phase};
use super::mock_site::{ACCOUNT_ID, FailMode, MockSite, MockState};
use super::result::{CheckinOutcome, CheckinResult};
use super::template::{self, Action, InteractiveRule, LoginMethod, SiteTemplate, StatusQuery};
use crate::config::{AUTH_OK, AppConfig, SiteConnection, TaskConfig, TaskSpec};
use std::path::{Path, PathBuf};
use std::sync::MutexGuard;
use std::sync::atomic::AtomicBool;

mod bind;
mod failure;
mod guard;
mod relogin;

fn enabled() -> bool {
    std::env::var("TIMERBOX_BROWSER_TESTS").is_ok_and(|v| !v.is_empty() && v != "0")
}

/// 端到端里等一次登录完成的时限。
///
/// 模拟站点是自动放行的，正常一两秒就完；给 20 秒是留机器慢的余量。绝不能沿用
/// 生产那 10 分钟 —— 一个坏掉的用例会让每个用例各等 10 分钟。
const E2E_BIND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// 整轮端到端的总看门狗。
///
/// 浏览器与 CDP 连接是外部进程，卡住时 Rust 这边没有任何超时会触发，测试二进制
/// 会一直「在跑」——CI 上表现成门禁挂一小时（真发生过：20 个用例里有 7 个失败，
/// 每个等满生产的 10 分钟授权超时）。到点直接以失败退出，宁可少跑几个用例，
/// 也不让整条流水线陪着等。
const E2E_WATCHDOG: std::time::Duration = std::time::Duration::from_secs(300);

/// 看门狗时长，可用 `TIMERBOX_E2E_WATCHDOG_SECS` 覆盖（本地排查卡死时用）。
fn watchdog_limit() -> std::time::Duration {
    std::env::var("TIMERBOX_E2E_WATCHDOG_SECS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|secs| *secs > 0)
        .map(std::time::Duration::from_secs)
        .unwrap_or(E2E_WATCHDOG)
}

fn arm_watchdog() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let limit = watchdog_limit();
        std::thread::spawn(move || {
            std::thread::sleep(limit);
            // 先刷新再说，然后立刻退出：到了这一步进程已经不受控（浏览器与 CDP
            // 在外部，Rust 侧没有能打断它们的超时）。但**不能就这么静默退出** ——
            // 之前只打一行「超时」，正在跑的那个用例的上下文全丢了，事后完全看不出
            // 卡在哪一步。这里把已完成的用例数与当前进展一并落出来。
            eprintln!(
                "端到端测试超过 {} 秒没有跑完，直接把这一轮判为失败（避免 CI 挂死）",
                limit.as_secs()
            );
            eprintln!("提示：设 TIMERBOX_E2E_WATCHDOG_SECS 可放宽；单跑可疑用例能拿到完整现场");
            let _ = std::io::Write::flush(&mut std::io::stderr());
            std::process::exit(1);
        });
    });
}

/// 没开开关就静默通过：不让常规的 `cargo test` 悄悄拉起浏览器。
fn guard() -> bool {
    if enabled() {
        arm_watchdog();
        true
    } else {
        eprintln!("跳过：设置 TIMERBOX_BROWSER_TESTS=1 启用浏览器端到端测试");
        false
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// 登录触发签到（AgentRouter 的类型）
    Relogin,
    /// 独立签到按钮 + 状态回查
    Independent,
}

struct Sandbox {
    /// 数据目录，同时装着隔离的浏览器配置
    dir: PathBuf,
    site: MockSite,
    tpl: &'static SiteTemplate,
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        // 先注销模板：否则并行结束的别的用例会查到这个站点的地址
        template::test_registry::unregister(self.tpl);
        // 浏览器刚退出时配置目录里的文件还被占着一小会儿（Chromium 的一组
        // 子进程退出有先有后）。直接 `remove_dir_all` 失败一次就不再重试，
        // 结果是每轮留下几十上百兆的垃圾 —— 攒够之后磁盘与目录扫描明显变慢，
        // 后面几个用例跟着超时。这里复用绑定撤销那套「占用就退让重试」。
        if let Err(error) = browser::remove_tree_with_retry(&self.dir) {
            eprintln!("清理端到端临时目录失败（{}）: {error}", self.dir.display());
        }
    }
}

fn leak(t: SiteTemplate) -> &'static SiteTemplate {
    Box::leak(Box::new(t))
}

fn method(provider: &str, label: &str) -> LoginMethod {
    LoginMethod {
        id: provider.into(),
        label: label.into(),
        button_text: label.into(),
        callback_api: format!("/api/oauth/{provider}"),
        // 提供方的登录页：停在这里就说明会话过期，需要人工重新登录
        interactive: vec![InteractiveRule {
            host: "127.0.0.1".into(),
            paths: vec![format!("/idp/{provider}/login")],
        }],
        consent: None,
        verified: false,
    }
}

fn sandbox(kind: Kind, already_messages: Vec<String>) -> Sandbox {
    sandbox_with(kind, already_messages, |_| {})
}

/// `decorate` 在登记模板之前改它：备用域名的用例靠它把模拟站点放到备用入口上。
fn sandbox_with(
    kind: Kind,
    already_messages: Vec<String>,
    decorate: impl FnOnce(&mut SiteTemplate),
) -> Sandbox {
    let site = super::mock_site::start();
    let mut draft = SiteTemplate {
        id: match kind {
            Kind::Relogin => "mock.relogin",
            Kind::Independent => "mock.independent",
        }
        .into(),
        version: 1,
        label: "MockRouter".into(),
        origin: site.origin.clone(),
        alt_origins: Vec::new(),
        // 站点与两个登录提供方都在同一个回环主机上
        hosts: vec!["127.0.0.1".into()],
        login_path: "/login".into(),
        self_api: "/api/user/self".into(),
        identity_id: "id".into(),
        identity_name: "display_name".into(),
        logout_api: "/api/user/logout".into(),
        logout_clear_keys: vec!["user".into()],
        action: match kind {
            Kind::Relogin => Action::Relogin {
                receipt_field: "checked_in".into(),
                already_messages,
                receipt_text: "签到成功，新增额度已到账".into(),
            },
            Kind::Independent => Action::Click {
                page: "/".into(),
                button_text: "签到".into(),
                action_api: "/api/checkin".into(),
                receipt_field: "checked_in".into(),
                status: StatusQuery {
                    api: "/api/checkin/status".into(),
                    done_field: "checked_in".into(),
                },
            },
        },
        methods: vec![method("github", "GitHub"), method("linuxdo", "LinuxDO")],
        // 模拟站点的用户对象带 quota；换算比例故意取 10，方便断言
        balance: Some(crate::checkin::template::BalanceSpec {
            field: "quota".into(),
            per_unit: 10,
        }),
    };
    decorate(&mut draft);
    let tpl = leak(draft);
    // 自动执行按模板 id 查内置注册表；模拟站点的模板临时登记进去，
    // 这样执行器走的是与生产完全相同的查找路径
    template::test_registry::register(tpl);
    let dir = std::env::temp_dir().join(format!("timerbox_e2e_{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    Sandbox { dir, site, tpl }
}

fn st(site: &MockSite) -> MutexGuard<'_, MockState> {
    site.state.lock().unwrap_or_else(|e| e.into_inner())
}

fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

fn fresh_conn(id: &str, tpl: &SiteTemplate) -> SiteConnection {
    SiteConnection {
        id: id.into(),
        template: tpl.id.clone(),
        origin: String::new(),
        login_method: "github".into(),
        account_id: ACCOUNT_ID.to_string(),
        account_label: "***".into(),
        auth_state: AUTH_OK.into(),
        user_agent: String::new(),
        ua_ch: None,
        bound_at: 0,
        paused_tasks: Vec::new(),
        verification: Default::default(),
    }
}

fn into_conn(id: &str, tpl: &'static SiteTemplate, ok: &BindSuccess) -> SiteConnection {
    SiteConnection {
        login_method: ok.login_method.clone(),
        account_id: ok.account_id.clone(),
        account_label: ok.account_label.clone(),
        user_agent: ok.user_agent.clone(),
        ua_ch: ok.ua_ch.clone(),
        bound_at: 1,
        ..fresh_conn(id, tpl)
    }
}

fn task(tpl: &SiteTemplate, conn: &SiteConnection) -> TaskConfig {
    TaskConfig {
        id: "site-checkin".into(),
        name: "MockRouter 签到".into(),
        enabled: true,
        cloud: false,
        schedule: crate::config::Schedule::default_checkin(),
        spec: TaskSpec::SiteCheckin {
            template: tpl.id.clone(),
            connection: conn.id.clone(),
        },
    }
}

fn run(sb: &Sandbox, conn: &SiteConnection, trigger: &str) -> CheckinResult {
    let cfg = AppConfig {
        site_connections: vec![conn.clone()],
        ..Default::default()
    };
    execute::run(&cfg, &task(sb.tpl, conn), Origin::Manual, trigger, &sb.dir)
}

fn do_bind(
    sb: &Sandbox,
    conn_id: &str,
    method: &str,
    reauth: Option<&SiteConnection>,
    cancel: &AtomicBool,
) -> Result<BindSuccess, String> {
    do_bind_at(sb, conn_id, method, reauth, cancel, "")
}

/// `origin`：用户选的站点入口，空值用主入口。
fn do_bind_at(
    sb: &Sandbox,
    conn_id: &str,
    method: &str,
    reauth: Option<&SiteConnection>,
    cancel: &AtomicBool,
    origin: &str,
) -> Result<BindSuccess, String> {
    let profile = browser::profile_dir(&sb.dir, conn_id);
    let label = sb
        .tpl
        .method(method)
        .expect("模板提供这种登录方式")
        .label
        .clone();
    let result = bind(&mut BindOptions {
        tpl: sb.tpl,
        origin: origin.to_string(),
        profile_dir: &profile,
        method_id: method.to_string(),
        reauth_for: reauth,
        cancel,
        // 自动化测试只等 20 秒。生产那 10 分钟是留给人填验证码的，测试等满它
        // 只会让一个坏掉的用例把整条门禁拖成一小时。
        timeout: E2E_BIND_TIMEOUT,
        headless: true,
        // 扮演用户：登录页出来后点选中的那个登录按钮。生产没有这一步 —— 由人点。
        on_ready: Some(Box::new(move |flow: &mut Flow<'_>, session: &str| {
            flow.click(
                session,
                &js_find_clickable(&label),
                std::time::Duration::from_secs(20),
            )
            .expect("点击登录按钮");
        })),
        // 模拟站点在回环上，不能被系统代理接管
        no_proxy: true,
    });
    if result.is_err() && std::env::var_os("TIMERBOX_BIND_TRACE").is_some() {
        let s = st(&sb.site);
        eprintln!(
            "[bind-trace] 站点收到的请求（{} 条）：{:?}",
            s.requests.len(),
            s.requests.iter().take(12).collect::<Vec<_>>()
        );
    }
    result
}

/// 完成一次首次绑定（模拟站点自动放行，相当于用户在窗口里登录完），
/// 并像命令层那样把这次登录的结果写进登记。
fn bound(sb: &Sandbox, method: &str) -> SiteConnection {
    st(&sb.site).auto_login_provider = true;
    let cancel = AtomicBool::new(false);
    let ok = do_bind(sb, "c1", method, None, &cancel).expect("首次绑定应成功");
    let conn = into_conn("c1", sb.tpl, &ok);
    execute::record_binding(&sb.dir, sb.tpl, &conn, &ok.receipt, chrono::Local::now());
    // 之后自动执行只能靠浏览器里已有的提供方会话
    st(&sb.site).auto_login_provider = false;
    conn
}

/// 同一个真实日期内要连续验证好几条路径时，清掉当天的业务日登记，
/// 让下一次触发可以继续往下走（生产里对应的是「到了第二天」）。
///
/// 推进模拟站点的业务日时要连同 [`next_day`] 一起用：适配器眼里只有站点的
/// 业务日，登记却按真实日期算，只推进前者会被判成「今天已处理过」。
fn reopen_today(sb: &Sandbox, conn: &SiteConnection) {
    let mut l = ledger::load(&sb.dir);
    ledger::reopen(&mut l, &execute::biz_key(sb.tpl, conn, &today()));
    ledger::save(&sb.dir, &l).unwrap();
}

/// 进入「第二天」：推进模拟站点的业务日，并清掉当天的登记。
fn next_day(sb: &Sandbox, conn: &SiteConnection) {
    st(&sb.site).day += 1;
    reopen_today(sb, conn);
}

/// Windows：命令行里带着某个字符串的进程数。用来确认没有留下浏览器进程。
#[cfg(windows)]
fn processes_mentioning(needle: &str) -> usize {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // 排除查询进程自己：它的命令行里就带着要查的目录名
    let script = format!(
        "@(Get-CimInstance Win32_Process | Where-Object {{ $_.ProcessId -ne $PID -and $_.CommandLine -like '*{needle}*' }}).Count"
    );
    let out = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .expect("启动 powershell");
    String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse()
        .unwrap_or(usize::MAX)
}

fn find_file_named(dir: &Path, name: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_file_named(&path, name) {
                return Some(found);
            }
        } else if path.file_name().is_some_and(|n| n == name) {
            return Some(path);
        }
    }
    None
}

// ---------------------------------------------------------------------------
