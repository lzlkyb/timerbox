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

use std::path::{Path, PathBuf};
use std::sync::MutexGuard;
use std::sync::atomic::AtomicBool;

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

fn enabled() -> bool {
    std::env::var("TIMERBOX_BROWSER_TESTS").is_ok_and(|v| !v.is_empty() && v != "0")
}

/// 没开开关就静默通过：不让常规的 `cargo test` 悄悄拉起浏览器。
fn guard() -> bool {
    if enabled() {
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
        let _ = std::fs::remove_dir_all(&self.dir);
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
    let site = super::mock_site::start();
    let tpl = leak(SiteTemplate {
        id: match kind {
            Kind::Relogin => "mock.relogin",
            Kind::Independent => "mock.independent",
        }
        .into(),
        version: 1,
        label: "MockRouter".into(),
        origin: site.origin.clone(),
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
    });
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
        login_method: "github".into(),
        account_id: ACCOUNT_ID.to_string(),
        account_label: "***".into(),
        auth_state: AUTH_OK.into(),
        user_agent: String::new(),
        ua_ch: None,
        bound_at: 0,
        paused_tasks: Vec::new(),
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
    let profile = browser::profile_dir(&sb.dir, conn_id);
    let label = sb
        .tpl
        .method(method)
        .expect("模板提供这种登录方式")
        .label
        .clone();
    bind(&mut BindOptions {
        tpl: sb.tpl,
        profile_dir: &profile,
        method_id: method.to_string(),
        reauth_for: reauth,
        cancel,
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
    })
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

/// 首次绑定：拿到站点账号、记下 UA，并把「首次登录就领了当天额度」作为回执带回来。
#[test]
fn bind_captures_account_and_first_login_receipt() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    st(&sb.site).auto_login_provider = true;
    let cancel = AtomicBool::new(false);
    let ok = do_bind(&sb, "c1", "github", None, &cancel).expect("首次绑定应成功");

    assert!(ok.captured, "授权回调应被直接捕获");
    assert_eq!(ok.account_id, "42");
    assert!(
        ok.account_label.contains('*'),
        "账号只能以脱敏形式保留: {}",
        ok.account_label
    );
    assert_eq!(ok.login_method, "github");
    assert!(!ok.user_agent.is_empty(), "要记下绑定时的浏览器 UA");
    assert!(
        matches!(ok.receipt, CheckinOutcome::CheckedIn { .. }),
        "首次登录领了当天的额度，得到 {:?}",
        ok.receipt
    );
    let s = st(&sb.site);
    assert_eq!(s.logins, 1);
    assert_eq!(s.logouts, 0, "绑定不涉及站点退出");
    assert!(s.requests.iter().any(|r| r == "GET /api/oauth/state"));
    assert!(
        s.requests.iter().any(|r| r == "GET /api/oauth/github"),
        "回调页应调用回调接口: {:?}",
        s.requests
    );
}

/// 选 Linux DO 登录时走另一条回调接口，按钮也按「LinuxDO」找。
#[test]
fn bind_with_the_other_login_method() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    st(&sb.site).auto_login_provider = true;
    let cancel = AtomicBool::new(false);
    let ok = do_bind(&sb, "c1", "linuxdo", None, &cancel).expect("首次绑定应成功");
    assert_eq!(ok.login_method, "linuxdo");
    assert!(
        st(&sb.site)
            .requests
            .iter()
            .any(|r| r == "GET /api/oauth/linuxdo")
    );
}

/// 主链路：绑定当天不再自动重登；第二天先退出再登录并拿到回执；
/// 浏览器关掉再打开之后，站点与提供方的会话都还在；用完的浏览器进程已退出。
#[test]
fn relogin_next_day_logs_out_first_and_gets_the_receipt() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    let conn = bound(&sb, "github");
    assert_eq!(st(&sb.site).logins, 1);

    // 绑定当天：定时触发不再登录
    let same = run(&sb, &conn, "定时");
    assert!(
        matches!(same.outcome, CheckinOutcome::Skipped { .. }),
        "{}",
        same.outcome.message()
    );
    assert_eq!(st(&sb.site).logins, 1, "绑定已拿到回执，同一天不能再登录");

    // 第二天
    next_day(&sb, &conn);
    let next = run(&sb, &conn, "定时");
    assert_eq!(next.site, "MockRouter");
    assert_eq!(next.account, conn.account_label);
    assert_eq!(next.login_method, "github");
    assert!(
        matches!(next.outcome, CheckinOutcome::CheckedIn { .. }),
        "第二天重登应拿到回执，得到 {}",
        next.outcome.message()
    );
    {
        let s = st(&sb.site);
        assert_eq!(s.logouts, 1, "重登之前必须先走站点的退出动作");
        assert_eq!(s.logins, 2);
        assert_eq!(s.last_ua, conn.user_agent, "自动执行要沿用绑定时的 UA");
        assert!(s.requests.contains(&"GET /api/user/logout".to_string()));
    }
    let ledger = ledger::load(&sb.dir);
    let biz = execute::biz_key(sb.tpl, &conn, &next.business_day);
    assert_eq!(ledger.days[&biz.key()].phase, Phase::Settled);

    // 第二天再点「执行」：不重复提交
    let again = run(&sb, &conn, "手动");
    assert!(matches!(again.outcome, CheckinOutcome::Skipped { .. }));
    assert_eq!(st(&sb.site).logins, 2);

    #[cfg(windows)]
    assert_eq!(
        processes_mentioning(&sb.dir.to_string_lossy()),
        0,
        "运行结束后不应留下使用这个配置目录的浏览器进程"
    );
}

/// 普通登录成功、没有签到回执：记「待确认」，不能当成成功，也不算失败。
#[test]
fn plain_login_without_receipt_is_unconfirmed() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    let conn = bound(&sb, "github");
    next_day(&sb, &conn);
    // 当天已经在别的客户端签过了，站点这次不会再发额度
    st(&sb.site).mark_checked_today();
    let r = run(&sb, &conn, "定时");
    assert!(
        matches!(r.outcome, CheckinOutcome::Unconfirmed { .. }),
        "{}",
        r.outcome.message()
    );
    assert_eq!(r.success(), 0);
    assert_eq!(r.failed(), 0, "待确认不算失败，不打扰用户");
    assert_eq!(st(&sb.site).logins, 2, "登录确实发生了");
}

/// 站点明确返回「今日已签到」：记「已签到」。前提是模板声明过这个关键字。
#[test]
fn explicit_already_signal_is_recorded_as_already_checked_in() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, vec!["已签到".into()]);
    let conn = bound(&sb, "github");
    next_day(&sb, &conn);
    {
        let mut s = st(&sb.site);
        // 当天已经在别的客户端签过了，站点这次只会说「今日已签到」
        s.mark_checked_today();
        s.explicit_already = true;
    }
    let r = run(&sb, &conn, "定时");
    assert_eq!(
        r.outcome,
        CheckinOutcome::AlreadyCheckedIn {
            evidence: "站点返回「今日已签到」".into()
        }
    );
    assert_eq!(r.success(), 1);
}

/// 提供方会话过期：新窗口停在提供方的登录页。暂停任务等重新授权；
/// 站点那边没有发生登录，之后的触发也不再提交。
#[test]
fn expired_provider_session_needs_reauth() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    let conn = bound(&sb, "github");
    next_day(&sb, &conn);
    st(&sb.site).expire_provider_on_logout = true;
    let r = run(&sb, &conn, "定时");
    assert!(r.outcome.pauses_task(), "得到 {}", r.outcome.message());
    assert!(
        r.outcome.detail().contains("GitHub"),
        "要说明是哪个提供方: {}",
        r.outcome.message()
    );
    assert_eq!(
        st(&sb.site).logins,
        1,
        "提供方没有放行，站点没有发生第二次登录"
    );

    let again = run(&sb, &conn, "手动");
    assert!(
        matches!(again.outcome, CheckinOutcome::Skipped { .. }),
        "授权问题落定后不再提交"
    );
}

/// 提交后回执丢失：站点其实已经处理了这次登录，但本机没拿到回执。
/// 记「待核实」并通知，之后的触发不重复提交。
#[test]
fn lost_receipt_after_submit_needs_verification_and_is_not_repeated() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    let conn = bound(&sb, "github");
    next_day(&sb, &conn);
    st(&sb.site).fail = FailMode::DropAfterApi;
    let started = std::time::Instant::now();
    let r = run(&sb, &conn, "定时");
    assert!(
        matches!(r.outcome, CheckinOutcome::NeedsVerification { .. }),
        "得到 {}",
        r.outcome.message()
    );
    assert_eq!(r.failed(), 1, "待核实需要通知用户");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(60),
        "回执请求已经失败，不该干等到超时"
    );
    {
        let s = st(&sb.site);
        assert_eq!(s.logins, 2, "站点那边其实已经登录并签到了");
        assert!(s.checked_in_today());
    }
    let again = run(&sb, &conn, "手动");
    assert!(matches!(again.outcome, CheckinOutcome::Skipped { .. }));
    assert_eq!(st(&sb.site).logins, 2, "结果不明时不能重复提交");
}

/// 提交之前的临时故障（站点退出接口 500）：不落定，稍后可以重来。
#[test]
fn transient_failure_before_submit_is_retryable() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    let conn = bound(&sb, "github");
    next_day(&sb, &conn);
    st(&sb.site).fail = FailMode::Api500;
    let r = run(&sb, &conn, "定时");
    assert!(r.outcome.is_retryable(), "得到 {}", r.outcome.message());
    assert_eq!(st(&sb.site).logins, 1, "还没走到登录就停下了");

    let biz = execute::biz_key(sb.tpl, &conn, &r.business_day);
    assert!(
        !ledger::load(&sb.dir).days.contains_key(&biz.key()),
        "提交前失败不应留下业务日登记"
    );

    let retry = run(&sb, &conn, "重试");
    assert!(
        matches!(retry.outcome, CheckinOutcome::CheckedIn { .. }),
        "重试应成功，得到 {}",
        retry.outcome.message()
    );
}

/// 站点改版、登录按钮没了：记站点异常，不提交，也不落定业务日。
#[test]
fn missing_login_button_is_rejected_without_submitting() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    let conn = fresh_conn("c1", sb.tpl);
    st(&sb.site).hide_login_button = true;
    let r = run(&sb, &conn, "定时");
    assert!(
        matches!(r.outcome, CheckinOutcome::SiteRejected { .. }),
        "{}",
        r.outcome.message()
    );
    assert_eq!(st(&sb.site).logins, 0);
    assert!(!r.outcome.settles_day());
}

/// 登录窗口没开出来（被浏览器的弹窗拦截器拦下）：站点和授权来源都没收到请求。
/// 这是「什么都没发生」，可以重做 —— 不能标成「结果待核实」占住这一天。
#[test]
fn blocked_login_window_is_retryable_not_unverified() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    let conn = fresh_conn("c1", sb.tpl);
    st(&sb.site).slow_state = true;
    let r = run(&sb, &conn, "定时");
    assert!(r.outcome.is_retryable(), "得到 {}", r.outcome.message());
    assert_eq!(st(&sb.site).logins, 0);
    let biz = execute::biz_key(sb.tpl, &conn, &r.business_day);
    assert!(
        !ledger::load(&sb.dir).days.contains_key(&biz.key()),
        "没有发生的提交不应留下业务日登记"
    );
}

/// 登录入口被改到白名单之外的主机：请求在离开浏览器之前就被拦下。
#[test]
fn popup_outside_allowlist_is_blocked_before_it_leaves_the_browser() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    let conn = fresh_conn("c1", sb.tpl);
    st(&sb.site).evil_popup = true;
    let r = run(&sb, &conn, "定时");
    assert!(
        matches!(r.outcome, CheckinOutcome::SiteRejected { ref detail } if detail.contains("越界")),
        "得到 {:?}",
        r.outcome
    );
    let s = st(&sb.site);
    assert_eq!(s.logins, 0);
    assert!(
        !s.requests.iter().any(|r| r.starts_with("GET /phish")),
        "越界请求到达了站点，导航守卫没有拦住: {:?}",
        s.requests
    );
}

/// 第二种签到类型：独立签到按钮 + 状态回查。
#[test]
fn independent_checkin_reports_receipt_and_status() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Independent, Vec::new());
    let conn = bound(&sb, "github");

    // 第二天：点签到，接口回执与状态回查一致
    next_day(&sb, &conn);
    let r = run(&sb, &conn, "定时");
    assert!(
        matches!(r.outcome, CheckinOutcome::CheckedIn { ref receipt } if receipt.contains("状态回查一致")),
        "得到 {}",
        r.outcome.message()
    );
    assert_eq!(st(&sb.site).checkin_calls, 1);

    // 站点已签、而登记里这一天还是空的（换了任务、或登记被清过）：回查直接得出
    // 「已签到」，不碰按钮。
    reopen_today(&sb, &conn);
    let again = run(&sb, &conn, "手动");
    assert!(
        matches!(again.outcome, CheckinOutcome::AlreadyCheckedIn { .. }),
        "得到 {}",
        again.outcome.message()
    );
    assert_eq!(st(&sb.site).checkin_calls, 1, "已签到的日子不应再点签到");
}

/// 提交后回执丢失，但站点支持状态回查：回查确认已签，不必标「待核实」。
#[test]
fn lost_receipt_is_resolved_by_status_query_when_available() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Independent, Vec::new());
    let conn = bound(&sb, "github");
    next_day(&sb, &conn);
    st(&sb.site).fail = FailMode::DropAfterApi;
    let r = run(&sb, &conn, "定时");
    assert!(
        matches!(r.outcome, CheckinOutcome::CheckedIn { ref receipt } if receipt.contains("回执丢失后状态回查")),
        "得到 {}",
        r.outcome.message()
    );
    assert_eq!(
        st(&sb.site).checkin_calls,
        1,
        "回查解决了悬案，不需要再提交一次"
    );
}

/// 独立签到遇到站点会话失效：暂停等重新授权，不碰签到按钮。
#[test]
fn independent_checkin_needs_reauth_when_site_session_expires() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Independent, Vec::new());
    let conn = bound(&sb, "github");
    next_day(&sb, &conn);
    // 站点让会话失效了
    st(&sb.site).sessions.clear();
    let r = run(&sb, &conn, "定时");
    assert!(r.outcome.pauses_task(), "得到 {}", r.outcome.message());
    assert_eq!(st(&sb.site).checkin_calls, 0, "没登录就不能点签到");
}

/// 会话落在隔离的浏览器配置目录里。断言它没有以明文落盘 —— 这是
/// 「Windows 用户级保护」在这台机器上成立的经验证据。
#[test]
fn session_is_not_stored_in_plaintext_in_the_profile() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    let _conn = bound(&sb, "github");
    let plaintext = st(&sb.site).last_session.clone();
    assert!(!plaintext.is_empty(), "站点应已签发会话");

    let profile = browser::profile_dir(&sb.dir, "c1");
    let cookie_db = find_file_named(&profile, "Cookies").expect("配置目录里应有 Cookie 数据库");
    let bytes = std::fs::read(&cookie_db).unwrap();
    assert!(
        !bytes.is_empty(),
        "Cookie 数据库是空的：会话没有写回配置目录"
    );
    assert!(
        !bytes
            .windows(plaintext.len())
            .any(|w| w == plaintext.as_bytes()),
        "站点会话 id 以明文出现在 {}",
        cookie_db.display()
    );
    let local_state =
        std::fs::read_to_string(profile.join("Local State")).expect("应有 Local State");
    assert!(
        local_state.contains("os_crypt"),
        "Local State 里没有 os_crypt 配置"
    );
    assert!(
        local_state.contains("encrypted_key"),
        "没有加密密钥记录，Cookie 可能未被加密"
    );
    eprintln!(
        "cookie 库 {} 字节；密钥保护方式: {}",
        bytes.len(),
        if local_state.contains("app_bound_encrypted_key") {
            "应用绑定加密（DPAPI + 应用绑定）"
        } else {
            "DPAPI 用户级保护"
        }
    );
}

#[test]
fn cancelling_binding_stops_it() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    let cancel = AtomicBool::new(true);
    let started = std::time::Instant::now();
    match do_bind(&sb, "c1", "github", None, &cancel) {
        Err(e) => assert!(e.contains("已取消"), "得到 {e}"),
        Ok(_) => panic!("预先取消的绑定不应成功"),
    }
    assert!(started.elapsed() < std::time::Duration::from_secs(30));
}

/// 重新授权必须登录成原来那个账号。
#[test]
fn reauth_requires_the_same_account() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    st(&sb.site).auto_login_provider = true;
    let mut other = fresh_conn("c1", sb.tpl);
    other.account_id = "99".into();
    let cancel = AtomicBool::new(false);
    match do_bind(&sb, "c1", "github", Some(&other), &cancel) {
        Err(e) => assert!(e.contains("不一致"), "得到 {e}"),
        Ok(_) => panic!("换账号登录不应通过重新授权"),
    }
}

/// 真实站点只读预检：只打开登录页核对入口，不点任何按钮、不登录、不带任何账号。
///
/// 默认不跑 —— 它访问公网。需要同时开两个开关：
///
/// ```text
/// TIMERBOX_BROWSER_TESTS=1 TIMERBOX_REAL_SITE=1 cargo test checkin::e2e::real_site -- --nocapture
/// ```
///
/// 用一次性的配置目录：浏览器里没有任何站点的 Cookie，这一次就是一次普通的匿名访问。
#[test]
fn real_site_login_entry_is_reachable() {
    if !enabled() || std::env::var("TIMERBOX_REAL_SITE").is_err() {
        eprintln!("跳过：真实站点预检需要 TIMERBOX_REAL_SITE=1");
        return;
    }
    let tpl = template::find("agentrouter.daily-login").expect("内置模板");
    let dir = std::env::temp_dir().join(format!(
        "timerbox_precheck_{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let profile = browser::profile_dir(&dir, "precheck");
    let mut browser = Browser::open(&LaunchOptions {
        profile_dir: &profile,
        headless: true,
        user_agent: None,
    })
    .expect("浏览器应能启动");
    let mut flow = Flow::new(&mut browser.cdp, tpl, vec![tpl.self_api.clone()], None);
    let (session, target) = main_page(flow.cdp).unwrap();
    flow.attach(&session, &target, TargetKind::Main, false);
    flow.navigate(&session, &format!("{}{}", tpl.origin, tpl.login_path))
        .unwrap();
    flow.wait_ready(&session, std::time::Duration::from_secs(30))
        .expect("登录页应能打开");
    assert!(
        flow.obs().blocked.is_none(),
        "导航守卫拦下了登录页: {:?}",
        flow.diagnostics()
    );

    let title = flow
        .eval(
            &session,
            "document.title",
            std::time::Duration::from_secs(5),
        )
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default();
    eprintln!("已打开 {} · 标题「{title}」", flow.session_url(&session));
    for m in &tpl.methods {
        let found = flow
            .locate(
                &session,
                &js_find_clickable(&m.button_text),
                std::time::Duration::from_secs(15),
            )
            .unwrap();
        eprintln!(
            "登录入口「{}」按文本「{}」查找：{}",
            m.label,
            m.button_text,
            if found.is_some() {
                "找到"
            } else {
                "没找到"
            }
        );
        assert!(
            found.is_some(),
            "登录页上按文本「{}」没找到「{}」入口，模板的 button_text 需要更新",
            m.button_text,
            m.label
        );
    }
    let ua = flow.eval(&session, js_user_agent(), std::time::Duration::from_secs(5));
    eprintln!(
        "浏览器标识：{}",
        ua.ok()
            .and_then(|v| v["ua"].as_str().map(str::to_string))
            .unwrap_or_else(|| "（读取失败）".into())
    );
    drop(flow);
    browser.close();
    let _ = std::fs::remove_dir_all(&dir);
}
