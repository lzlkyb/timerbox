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
}

#[cfg(windows)]
impl Drop for ProcessJob {
    fn drop(&mut self) {
        // 关闭最后一个句柄 = 结束作业里的全部进程（KILL_ON_JOB_CLOSE）
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}

pub fn find_browser() -> Option<PathBuf> {
    if let Some(explicit) = crate::diag::debug_env(ENV_BROWSER_EXE) {
        let p = PathBuf::from(explicit.trim());
        if p.is_file() {
            return Some(p);
        }
        log::warn!("{ENV_BROWSER_EXE} 指向的文件不存在: {}", p.display());
    }
    let pf = std::env::var("ProgramFiles").unwrap_or_default();
    let pf_x86 = std::env::var("ProgramFiles(x86)").unwrap_or_default();
    let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
    [
        format!("{pf_x86}\\Microsoft\\Edge\\Application\\msedge.exe"),
        format!("{pf}\\Microsoft\\Edge\\Application\\msedge.exe"),
        format!("{local}\\Microsoft\\Edge\\Application\\msedge.exe"),
        format!("{pf}\\Google\\Chrome\\Application\\chrome.exe"),
        format!("{pf_x86}\\Google\\Chrome\\Application\\chrome.exe"),
        format!("{local}\\Google\\Chrome\\Application\\chrome.exe"),
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|p| p.is_file())
}

pub fn launch(opts: &LaunchOptions) -> Result<BrowserProcess> {
    // 单元测试不得启动浏览器：见 browser::browser_tests_enabled。
    #[cfg(test)]
    if !super::browser_tests_enabled() {
        return Err(anyhow!(
            "测试没有启用浏览器（需要 TIMERBOX_BROWSER_TESTS=1），已拒绝启动"
        ));
    }
    let exe = find_browser().ok_or_else(|| anyhow!("没有找到 Microsoft Edge 或 Chrome"))?;
    std::fs::create_dir_all(opts.profile_dir)
        .with_context(|| format!("创建浏览器配置目录失败: {}", opts.profile_dir.display()))?;
    let port_file = opts.profile_dir.join("DevToolsActivePort");
    // 上次异常退出可能留下旧文件。不先删掉就可能读到已失效的端口，
    // 表现为「浏览器起来了但连不上」。
    let _ = std::fs::remove_file(&port_file);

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
    args.push("about:blank".into());

    let mut cmd = Command::new(&exe);
    // 三个流都必须接到 null：接了管道又不读，浏览器写满缓冲区后会整个卡住。
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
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
            bail!(
                "浏览器启动后立即退出（{status}）。通常是因为另一个浏览器进程正在使用同一个配置目录"
            );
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

#[cfg(not(windows))]
fn kill_tree(child: &mut Child) -> bool {
    child.kill().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_file_requires_port_and_devtools_path() {
        let dir = std::env::temp_dir().join(format!("timerbox_launch_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("DevToolsActivePort");

        std::fs::write(&f, "").unwrap();
        assert_eq!(read_port_file(&f), None, "空文件说明还没写完");

        std::fs::write(&f, "52871").unwrap();
        assert_eq!(read_port_file(&f), None, "缺少 WS 路径");

        std::fs::write(&f, "0\n/devtools/browser/x\n").unwrap();
        assert_eq!(read_port_file(&f), None, "端口 0 不是有效端口");

        std::fs::write(&f, "52871\n/devtools/browser/abc\n").unwrap();
        assert_eq!(
            read_port_file(&f),
            Some((52871, "/devtools/browser/abc".into()))
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 浏览器在 Windows 上是一定存在的（Win10/11 自带 Edge）。这里只验证「找得到」，
    /// 不启动它 —— 测试里没有显式启用浏览器时 launch 会直接拒绝。
    #[test]
    #[cfg(windows)]
    fn edge_or_chrome_is_discovered_on_windows() {
        let exe = find_browser().expect("Windows 上应能找到 Edge 或 Chrome");
        assert!(exe.is_file(), "{}", exe.display());
    }

    /// 没有显式启用时，测试里的启动请求必须被拒绝，而不是真的开出浏览器。
    #[test]
    fn launch_is_refused_in_tests_unless_explicitly_enabled() {
        if crate::checkin::browser::browser_tests_enabled() {
            eprintln!("跳过：本进程已启用浏览器端到端测试");
            return;
        }
        let dir =
            std::env::temp_dir().join(format!("timerbox_launch_guard_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let err = launch(&LaunchOptions {
            profile_dir: &dir,
            headless: true,
            user_agent: None,
        })
        .err()
        .expect("未启用浏览器时 launch 应失败");
        assert!(err.to_string().contains("TIMERBOX_BROWSER_TESTS"), "{err}");
        assert!(
            std::fs::read_dir(&dir).unwrap().next().is_none(),
            "被拒绝的启动不应留下任何浏览器文件"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 起一个会挂住一阵的子进程。不启动浏览器，只用系统自带的命令。
    #[cfg(windows)]
    fn sleeper() -> Child {
        Command::new("cmd")
            .args(["/C", "ping -n 60 127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("应能启动 cmd")
    }

    /// 进程是否还在跑。
    #[cfg(windows)]
    fn is_alive(pid: u32) -> bool {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        // SAFETY: 按 Win32 约定调用；句柄在本函数内打开、本函数内关闭
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                // 进程已经不存在（或无权查询）
                return false;
            }
            let mut code = 0u32;
            let queried = GetExitCodeProcess(handle, &mut code);
            CloseHandle(handle);
            queried != 0 && code == STILL_ACTIVE as u32
        }
    }

    /// 作业句柄一关，作业里的进程就得结束。
    #[cfg(windows)]
    #[test]
    fn closing_the_job_handle_ends_its_processes() {
        let mut child = sleeper();
        let job = ProcessJob::assign(&child).expect("作业对象应创建成功");
        assert!(
            child.try_wait().unwrap().is_none(),
            "放着不管时它应该还活着"
        );
        drop(job);

        let deadline = Instant::now() + Duration::from_secs(10);
        while child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "作业句柄关闭 10 秒后进程仍在");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// 「应用」那一半：启动一个子进程放进作业，把它的 pid 报回去，然后原地挂住，
    /// 等父测试把自己强行结束。
    #[cfg(windows)]
    fn job_object_helper(report: &Path) {
        let mut child = sleeper();
        let job = ProcessJob::assign(&child).expect("作业对象应创建成功");
        std::fs::write(report, child.id().to_string()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        drop(job);
    }

    /// 真正要保证的事：**应用进程被强行结束**时，它启动的进程跟着走。
    ///
    /// 自己杀自己是测不出来的，所以把测试程序再起一份当「应用」：它启动子进程、
    /// 放进作业、报回 pid，然后被 TerminateProcess。应用被更新安装器 `exit`、
    /// 崩溃、被任务管理器结束，走的都是这条路径 —— 父进程没了，没有任何代码
    /// 能去收拾子进程，只能靠操作系统。
    #[cfg(windows)]
    #[test]
    fn processes_in_the_job_die_with_their_parent_process() {
        const HELPER: &str = "TIMERBOX_JOB_OBJECT_HELPER";
        if let Ok(report) = std::env::var(HELPER) {
            job_object_helper(Path::new(&report));
            return;
        }

        let dir = std::env::temp_dir().join(format!("timerbox_job_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let report = dir.join("pid");
        let mut app = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "checkin::browser::launch::tests::processes_in_the_job_die_with_their_parent_process",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(HELPER, &report)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("应能再起一份测试程序");

        // 等「应用」报回子进程 pid
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut pid = None;
        while pid.is_none() && Instant::now() < deadline {
            pid = std::fs::read_to_string(&report)
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok());
            if pid.is_none() {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        let Some(pid) = pid else {
            let _ = app.kill();
            let _ = app.wait();
            panic!("辅助进程没有报回子进程 pid");
        };
        assert!(is_alive(pid), "子进程应该在跑");

        // 强行结束「应用」。它手里的作业句柄被系统关闭 → 作业里的进程全部结束
        app.kill().expect("应能结束辅助进程");
        app.wait().unwrap();

        let deadline = Instant::now() + Duration::from_secs(10);
        while is_alive(pid) {
            assert!(
                Instant::now() < deadline,
                "应用被结束后，它启动的进程 10 秒后仍在（pid {pid}）"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
