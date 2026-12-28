//! 启动应用管理的独立浏览器进程，并发现它的 DevTools 端点。
//!
//! 复用系统里已有的 Edge / Chrome，不随包分发浏览器内核。每个站点授权使用一个
//! 隔离的配置目录：续登需要的站点与授权来源会话保存在这个目录里，由 Chromium
//! 按当前 Windows 用户加密。
//!
//! 进程生命周期只有一条规则：**谁启动谁收尾**。正常结束走 CDP `Browser.close`，
//! 等它自己退出（顺便把 Cookie 落盘）；超时再结束整棵进程树。`Drop` 里还有一道
//! 兜底，保证流程中途出错时不会留下一个带着登录会话的无头浏览器。

use anyhow::{Context, Result, anyhow, bail};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// 开发与诊断时可以指定浏览器可执行文件（仅 debug 构建生效，见 `diag`）；
/// 留空按 Edge → Chrome 的顺序找。
const ENV_BROWSER_EXE: &str = "TIMERBOX_BROWSER_EXE";
const START_TIMEOUT: Duration = Duration::from_secs(30);

pub struct LaunchOptions<'a> {
    pub profile_dir: &'a Path,
    pub headless: bool,
    /// 与首次绑定时的浏览器保持同一 UA，避免授权来源把自动执行当成另一台设备。
    pub user_agent: Option<&'a str>,
    /// 不走系统代理。
    ///
    /// 只有端到端测试置 true：模拟站点在 127.0.0.1 上，而开发机常挂着系统代理；
    /// 浏览器若把回环请求交给代理，代理一拒绝就报 ERR_SOCKET_NOT_CONNECTED，
    /// 用例随机失败、重跑又好了。生产必须走系统代理（很多用户只能靠它出网）。
    pub no_proxy: bool,
}

pub struct BrowserProcess {
    child: Child,
    /// 浏览器所在的作业对象；句柄一关（含进程被结束时由系统关闭），浏览器跟着结束。
    /// 只为它的 Drop 而存在。
    #[cfg(windows)]
    _job: Option<ProcessJob>,
    pub profile_dir: PathBuf,
    /// 浏览器级调试地址，形如 `ws://127.0.0.1:<port>/devtools/browser/<uuid>`
    pub ws_url: String,
}

/// 把浏览器进程放进去的作业对象。最后一个句柄关闭时，作业里的进程全部结束。
///
/// 应用自己被结束的时候 Windows 不会替父进程回收子进程：一个带着登录会话的
/// 无头浏览器会一直挂着，并且占着配置目录 —— 下一次用同一个配置目录启动，
/// 新进程只会被转交给它然后自己退出（退出码 21），表现为「签到一直失败」，
/// 直到有人手动结束那些看不见的进程。
///
/// 触发的方式不止一种：更新安装时插件直接 `exit`、崩溃、任务管理器结束、关机。
/// 逐条路径去收拾很容易漏，所以交给操作系统：应用一没，句柄随之关闭，
/// 浏览器（连同它自己拉起的渲染、GPU 等子进程）跟着走。
#[cfg(windows)]
struct ProcessJob(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl ProcessJob {
    /// 给 `child` 建一个「随句柄关闭而结束」的作业并把它放进去。
    ///
    /// 失败返回 `None`：调用方照常运行，只是少了这道兜底（`Drop` 里的结束进程树
    /// 仍然在）。
    fn assign(child: &Child) -> Option<Self> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };

        // SAFETY: 纯 Win32 调用，句柄的有效性由下面的控制流保证 —— 任何一步失败
        // 都先关掉已经拿到的句柄再返回；成功时所有权交给 Self，由 Drop 关闭。
        // 只读 `child` 的进程句柄（Child 在整个调用期间被借用，不会关闭它）。
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let sized = std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
            let configured = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const _,
                sized,
            );
            if configured == 0 || AssignProcessToJobObject(job, child.as_raw_handle()) == 0 {
                CloseHandle(job);
                return None;
            }
            Some(Self(job))
        }
    }

    /// 作业里还有几个活着的进程（含主进程）。
    ///
    /// 主进程退出不代表整棵树停了：Chromium 的 renderer / GPU / utility 子进程
    /// 退出有先有后，它们还在写配置目录时，下一次用同一个目录打开浏览器会立刻
    /// 失败（`RESULT_CODE_PROFILE_IN_USE`，退出码 21）。关闭之后要能问出
    /// 「真的都停了没有」，这是唯一可靠的判据 —— 主进程的 `try_wait` 看不出子进程。
    ///
    /// 查不到时返回 `None`（作业对象没建成、或系统调用失败），调用方据此保守处理。
    fn active_processes(&self) -> Option<u32> {
        use windows_sys::Win32::System::JobObjects::{
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JobObjectBasicAccountingInformation,
            QueryInformationJobObject,
        };
        // SAFETY: 只读查询，句柄由 Self 持有且调用期间有效；输出缓冲区按类型给足大小。
        unsafe {
            let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
            let sized = std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32;
            let ok = QueryInformationJobObject(
                self.0,
                JobObjectBasicAccountingInformation,
                &mut info as *mut _ as *mut _,
                sized,
                std::ptr::null_mut(),
            );
            (ok != 0).then_some(info.ActiveProcesses)
        }
    }
}

#[cfg(windows)]
impl Drop for ProcessJob {
    fn drop(&mut self) {
        // 关闭最后一个句柄 = 结束作业里的全部进程（KILL_ON_JOB_CLOSE）
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}

#[cfg(windows)]
pub fn find_browser() -> Option<PathBuf> {
    let (edge, chrome) = windows_browsers();
    edge.or(chrome)
}

#[cfg(windows)]
fn windows_browsers() -> (Option<PathBuf>, Option<PathBuf>) {
    if let Some(explicit) = crate::diag::debug_env(ENV_BROWSER_EXE) {
        let p = PathBuf::from(explicit.trim());
        if p.is_file() {
            return (Some(p), None);
        }
        log::warn!("{ENV_BROWSER_EXE} 指向的文件不存在: {}", p.display());
    }
    let pf = std::env::var("ProgramFiles").unwrap_or_default();
    let pf_x86 = std::env::var("ProgramFiles(x86)").unwrap_or_default();
    let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
    let edge = [
        format!("{pf_x86}\\Microsoft\\Edge\\Application\\msedge.exe"),
        format!("{pf}\\Microsoft\\Edge\\Application\\msedge.exe"),
        format!("{local}\\Microsoft\\Edge\\Application\\msedge.exe"),
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|p| p.is_file());
    let chrome = [
        format!("{pf}\\Google\\Chrome\\Application\\chrome.exe"),
        format!("{pf_x86}\\Google\\Chrome\\Application\\chrome.exe"),
        format!("{local}\\Google\\Chrome\\Application\\chrome.exe"),
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|p| p.is_file());
    (edge, chrome)
}

/// macOS 的浏览器是一个 `.app` 包，可执行文件在 `Contents/MacOS/` 下。
///
/// 以前这里只有上面那份 Windows 路径表：`ProgramFiles` 等在 mac 上不存在，
/// 六条全是空串拼出来的废路径，**结果永远是 `None`**。表现是 mac 上每一个
/// 站点签到任务都秒失败「没有找到 Microsoft Edge 或 Chrome」，与网络、账号无关。
///
/// 同时查 `/Applications` 与用户目录下的 `~/Applications`：装在后者是允许的，
/// 只查系统目录会让一部分人永远用不了签到。
#[cfg(target_os = "macos")]
pub fn find_browser() -> Option<PathBuf> {
    if let Some(explicit) = crate::diag::debug_env(ENV_BROWSER_EXE) {
        let p = PathBuf::from(explicit.trim());
        if p.is_file() {
            return Some(p);
        }
        log::warn!("{ENV_BROWSER_EXE} 指向的文件不存在: {}", p.display());
    }
    // 优先 Chrome 再 Edge：两者都安装时用户多半日常在用 Chrome，登录态也更可能有
    const APPS: [(&str, &str); 2] = [
        ("Google Chrome.app", "Google Chrome"),
        ("Microsoft Edge.app", "Microsoft Edge"),
    ];
    let mut roots = vec![PathBuf::from("/Applications")];
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home).join("Applications"));
    }
    for root in roots {
        for (bundle, exe) in APPS {
            let p = root.join(bundle).join("Contents/MacOS").join(exe);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// 其它平台（Linux 等）没有内置的查找表：只能靠 `TIMERBOX_BROWSER_EXE` 显式指定。
#[cfg(not(any(windows, target_os = "macos")))]
pub fn find_browser() -> Option<PathBuf> {
    let explicit = crate::diag::debug_env(ENV_BROWSER_EXE)?;
    let p = PathBuf::from(explicit.trim());
    p.is_file().then_some(p)
}

/// 组装浏览器启动参数（拆出来便于单测守卫关键参数，不用真的开浏览器）。
fn launch_args(opts: &LaunchOptions) -> Vec<String> {
    let mut args: Vec<String> = vec![
        // 0 = 随机端口，写进 DevToolsActivePort。不用固定端口：既避免与别的
        // 调试会话撞车，也不给本机其它进程留下一个可猜的入口。
        "--remote-debugging-port=0".into(),
        format!("--user-data-dir={}", opts.profile_dir.display()),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        // 隔离的配置目录不该挂上 Windows 账号
        "--disable-sync".into(),
        "--disable-background-networking".into(),
        // 新版 Chromium 开启远程调试端口时会把 navigator.webdriver 置为 true。
        // 星驰登录页挂着 Cloudflare Turnstile，检测到自动化标记会直接报「验证失败」，
        // 用户连人工验证都过不了。这里只去掉浏览器自带的自动化标记；人机验证仍然
        // 由用户在窗口里亲自完成。
        "--disable-blink-features=AutomationControlled".into(),
    ];
    if opts.headless {
        args.extend(
            [
                "--headless=new",
                "--hide-scrollbars",
                "--mute-audio",
                "--window-size=1280,900",
            ]
            .map(String::from),
        );
    } else {
        args.push("--window-size=1120,860".into());
    }
    if let Some(ua) = opts.user_agent {
        args.push(format!("--user-agent={ua}"));
    }
    if opts.no_proxy {
        args.push("--no-proxy-server".into());
    }
    args.push("about:blank".into());
    args
}

pub fn launch(opts: &LaunchOptions) -> Result<BrowserProcess> {
    #[cfg(test)]
    ensure_browser_tests_enabled()?;
    let exe = find_browser().ok_or_else(|| anyhow!("没有找到 Microsoft Edge 或 Chrome"))?;
    launch_exe(opts, &exe)
}

/// 仅用于用完即删的窗口。永久配置不能在不同浏览器之间混用。
#[cfg(windows)]
pub(super) fn launch_temporary(opts: &LaunchOptions) -> Result<BrowserProcess> {
    #[cfg(test)]
    ensure_browser_tests_enabled()?;
    let (edge, chrome) = windows_browsers();
    let Some(edge) = edge else {
        let chrome = chrome.ok_or_else(|| anyhow!("没有找到 Microsoft Edge 或 Chrome"))?;
        return launch_exe(opts, &chrome);
    };
    try_temporary(
        opts.profile_dir,
        &edge,
        chrome.as_deref(),
        |exe, profile_dir| {
            launch_exe(
                &LaunchOptions {
                    profile_dir,
                    ..*opts
                },
                exe,
            )
        },
    )
}

#[cfg(windows)]
fn try_temporary<T>(
    root: &Path,
    edge: &Path,
    chrome: Option<&Path>,
    mut start: impl FnMut(&Path, &Path) -> Result<T>,
) -> Result<T> {
    // 进程提前退出也可能留下子进程。两次尝试用独立目录，由调用者统一清理。
    let first = start(edge, &root.join("edge"));
    if let (Err(err), Some(chrome)) = (&first, chrome)
        && err
            .downcast_ref::<std::process::ExitStatus>()
            .is_some_and(|s| matches!(s.code(), Some(0 | 21)))
    {
        log::warn!("临时窗口改用 Chrome 重试");
        return start(chrome, &root.join("chrome"));
    }
    first
}

fn early_exit(exe: &Path, status: std::process::ExitStatus) -> anyhow::Error {
    let name = match exe.file_name().and_then(|s| s.to_str()) {
        Some("msedge.exe" | "Microsoft Edge") => "Edge",
        Some("chrome.exe" | "Google Chrome") => "Chrome",
        _ => "浏览器",
    };
    let advice = match status.code() {
        Some(21) => "配置目录可能被占用，请关闭上次的授权窗口后重试",
        Some(0) if cfg!(windows) => "请退出 TimerBox，以普通用户身份重新打开后重试",
        _ => "请检查浏览器能否正常打开，并更新到最新版本",
    };
    log::warn!("浏览器启动未完成：{name} 提前退出（{status}）");
    anyhow::Error::msg(status).context(format!("{name} 在窗口就绪前退出（{status}）。{advice}"))
}

#[cfg(test)]
fn ensure_browser_tests_enabled() -> Result<()> {
    if !super::browser_tests_enabled() {
        return Err(anyhow!(
            "测试没有启用浏览器（需要 TIMERBOX_BROWSER_TESTS=1），已拒绝启动"
        ));
    }
    Ok(())
}

fn launch_exe(opts: &LaunchOptions, exe: &Path) -> Result<BrowserProcess> {
    std::fs::create_dir_all(opts.profile_dir)
        .with_context(|| format!("创建浏览器配置目录失败: {}", opts.profile_dir.display()))?;
    let port_file = opts.profile_dir.join("DevToolsActivePort");
    // 上次异常退出可能留下旧文件。不先删掉就可能读到已失效的端口，
    // 表现为「浏览器起来了但连不上」。
    let _ = std::fs::remove_file(&port_file);

    let args = launch_args(opts);

    let mut cmd = Command::new(exe);
    // 三个流都必须接到 null：接了管道又不读，浏览器写满缓冲区后会整个卡住。
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // macOS/Linux：让浏览器自成进程组，收尾时按组结束才能带走 renderer/GPU 子进程。
    // 不加这一句，`kill_tree` 里的 `kill -<pid>` 打的是主进程所在的组（也就是我们
    // 自己的组），等于没打 —— 更糟的是会把 TimerBox 自己一起带走。
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        cmd.process_group(0);
    }
    let mut child = cmd
        .spawn()
        .with_context(|| format!("启动浏览器失败: {}", exe.display()))?;
    // 趁浏览器还没来得及拉起子进程，立刻把它放进作业：之后它拉起的所有进程
    // 都在作业里，应用被结束时一起走。
    #[cfg(windows)]
    let job = ProcessJob::assign(&child);
    #[cfg(windows)]
    if job.is_none() {
        log::warn!("无法把浏览器进程放进作业对象：应用被结束时它可能残留");
    }

    let started = Instant::now();
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Err(early_exit(exe, status));
        }
        if let Some((port, path)) = read_port_file(&port_file) {
            return Ok(BrowserProcess {
                child,
                #[cfg(windows)]
                _job: job,
                profile_dir: opts.profile_dir.to_path_buf(),
                ws_url: format!("ws://127.0.0.1:{port}{path}"),
            });
        }
        if started.elapsed() > START_TIMEOUT {
            kill_tree(&mut child);
            bail!(
                "浏览器在 {} 秒内没有开出调试端口（可能被系统策略禁用了远程调试）",
                START_TIMEOUT.as_secs()
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn read_port_file(path: &Path) -> Option<(u16, String)> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut lines = text.lines();
    let port = lines.next()?.trim().parse::<u16>().ok()?;
    let ws_path = lines.next()?.trim().to_string();
    // 文件是先创建再写入的，空内容或半截内容都说明还没写完
    (port > 0 && ws_path.starts_with("/devtools/")).then_some((port, ws_path))
}

impl BrowserProcess {
    pub fn is_exited(&mut self) -> bool {
        self.child.try_wait().is_ok_and(|s| s.is_some())
    }

    /// 等浏览器自行退出。正常关闭时 Chromium 会把 Cookie 写回配置目录，
    /// 所以能等就等；强杀可能丢掉刚写进去的会话。
    pub fn wait_exit(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if self.is_exited() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        self.is_exited()
    }

    pub fn kill_tree(&mut self) -> bool {
        kill_tree(&mut self.child)
    }

    /// 整棵进程树是否已经停干净（主进程 + 全部子进程）。
    ///
    /// 只看主进程是不够的：它退了之后 renderer / GPU 可能还在写配置目录，
    /// 于是下一次用同一目录启动会报 `RESULT_CODE_PROFILE_IN_USE`。
    /// Windows 用作业对象问准确答案；其它平台没有作业对象（mac 用进程组），
    /// 退回主进程判断 —— `RESULT_CODE_PROFILE_IN_USE` 是 Windows 特有的问题。
    pub fn is_fully_stopped(&mut self) -> bool {
        let main_gone = self.is_exited();
        #[cfg(windows)]
        {
            match self._job.as_ref().and_then(ProcessJob::active_processes) {
                Some(alive) => main_gone && alive == 0,
                None => main_gone,
            }
        }
        #[cfg(not(windows))]
        {
            main_gone
        }
    }

    /// 等到整棵进程树停干净。超时返回 false。
    pub fn wait_fully_stopped(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if self.is_fully_stopped() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for BrowserProcess {
    fn drop(&mut self) {
        if !self.is_exited() {
            self.kill_tree();
        }
    }
}

/// 结束整棵进程树。Chromium 有一组子进程（渲染、GPU、网络服务），
/// 只结束主进程不保证它们一起走。
#[cfg(windows)]
fn kill_tree(child: &mut Child) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // /T 连同子进程，/F 强制；CREATE_NO_WINDOW 避免在无控制台的应用里闪出黑窗
    match Command::new("taskkill")
        .args(["/PID", &child.id().to_string(), "/T", "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    {
        Ok(out) => out.status.success() || child.kill().is_ok(),
        Err(_) => child.kill().is_ok(),
    }
}

/// macOS/Linux：用进程组结束整棵树。
///
/// 只 `child.kill()` 会留下 renderer / GPU 子进程。它们继续占着
/// `--user-data-dir` 指向的配置目录，下一次启动 Chromium 就报
/// `RESULT_CODE_PROFILE_IN_USE`（21）然后立刻退出，被上层记成「浏览器启动后立即退出」
/// 这种看不出因果的错误 —— 而真正的原因是上一次没清干净。
///
/// 启动时用 `process_group(0)` 让子进程自成一组（见 `launch`），这里对 `-pid` 发信号
/// 就能一次带走整组。先 TERM 给它收尾的机会，短暂等待后再 KILL 兜底。
#[cfg(not(windows))]
fn kill_tree(child: &mut Child) -> bool {
    let pid = child.id();

    // 对整组发信号：`-<pid>` 里的负号就是「进程组」的意思。
    // 组不存在（浏览器已正常退出）时 kill 会返回非零，这里不当作失败。
    fn signal_group(pid: u32, sig: &str) {
        let _ = Command::new("kill")
            .args([sig, &format!("-{pid}")])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    signal_group(pid, "-TERM");
    // 最多等 1 秒让 Chromium 自己收尾，超时再强杀
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut exited = false;
    while Instant::now() < deadline {
        if child.try_wait().ok().flatten().is_some() {
            exited = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // 主进程退了不代表子进程也退了，照样补一刀（组不存在时是空操作）
    signal_group(pid, "-KILL");
    exited || child.kill().is_ok()
}

#[cfg(test)]
mod tests;
