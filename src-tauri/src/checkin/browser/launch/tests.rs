use super::*;

#[cfg(windows)]
fn exited(browser: &str, code: u32) -> anyhow::Error {
    use std::os::windows::process::ExitStatusExt;
    early_exit(Path::new(browser), std::process::ExitStatus::from_raw(code))
}

#[cfg(windows)]
#[test]
fn only_profile_in_use_suggests_a_busy_directory() {
    let message = exited("msedge.exe", 0).to_string();
    assert!(
        message.contains("Edge") && message.contains('0'),
        "{message}"
    );
    assert!(!message.contains("占用"));
    assert!(!exited("chrome.exe", 1).to_string().contains("占用"));
    assert!(exited("chrome.exe", 21).to_string().contains("占用"));
}

#[cfg(windows)]
#[test]
fn temporary_window_retries_once_with_an_independent_directory() {
    let root = Path::new("临时 授权");
    let mut attempts = Vec::new();
    let result = try_temporary(
        root,
        Path::new("msedge.exe"),
        Some(Path::new("chrome.exe")),
        |exe, dir| {
            attempts.push((exe.to_owned(), dir.to_owned()));
            if attempts.len() == 1 {
                Err(exited("msedge.exe", 0))
            } else {
                Ok(())
            }
        },
    );
    result.unwrap();
    assert_eq!(
        attempts,
        vec![
            (PathBuf::from("msedge.exe"), root.join("edge")),
            (PathBuf::from("chrome.exe"), root.join("chrome")),
        ]
    );
}

#[cfg(windows)]
#[test]
fn temporary_window_opens_and_cleans_up_real_browsers_when_enabled() {
    use crate::checkin::browser::{Browser, browser_tests_enabled, remove_tree_with_retry};
    if !browser_tests_enabled() {
        return;
    }
    let root = std::env::temp_dir().join(format!("TimerBox 授权 {}", uuid::Uuid::new_v4()));
    let opts = LaunchOptions {
        profile_dir: &root,
        headless: false,
        user_agent: None,
        no_proxy: true,
    };
    let result = Browser::open_temporary(&opts).map(Browser::close);
    remove_tree_with_retry(&root).unwrap();
    result.unwrap();

    if let (Some(edge), Some(chrome)) = windows_browsers() {
        // 只模拟首个进程的提前退出，第二次真实开关 Chrome 空白窗口。
        let result = try_temporary(&root, &edge, Some(&chrome), |exe, profile_dir| {
            if exe == edge {
                return Err(exited("msedge.exe", 0));
            }
            launch_exe(
                &LaunchOptions {
                    profile_dir,
                    ..opts
                },
                exe,
            )
        })
        .and_then(Browser::connect)
        .map(Browser::close);
        remove_tree_with_retry(&root).unwrap();
        result.unwrap();
    }
}

#[cfg(windows)]
#[test]
fn temporary_window_does_not_retry_success_missing_alternative_or_unrelated_errors() {
    let chrome = Some(Path::new("chrome.exe"));
    for (alternate, outcome) in [
        (chrome, Ok(())),
        (None, Err(exited("msedge.exe", 0))),
        (chrome, Err(anyhow!("创建目录失败"))),
        (chrome, Err(exited("msedge.exe", 1))),
    ] {
        let expected = outcome.as_ref().err().map(ToString::to_string);
        let mut outcome = Some(outcome);
        let result = try_temporary(
            Path::new("tmp"),
            Path::new("msedge.exe"),
            alternate,
            |_, _| outcome.take().expect("不应重试"),
        );
        assert_eq!(result.err().map(|e| e.to_string()), expected);
    }
}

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

/// 远程调试端口会让新版 Chromium 把 `navigator.webdriver` 置为 true，星驰登录页的
/// Cloudflare Turnstile 会因此报「验证失败」。启动参数必须带上禁用自动化标记的开关。
#[test]
fn launch_args_suppress_the_automation_flag() {
    let dir = std::env::temp_dir().join("timerbox_launch_args");
    let args = launch_args(&LaunchOptions {
        profile_dir: &dir,
        headless: false,
        user_agent: None,
        no_proxy: false,
    });
    assert!(
        args.iter()
            .any(|a| a == "--disable-blink-features=AutomationControlled"),
        "缺少禁用自动化标记的参数，Turnstile 会判定自动化并验证失败：{args:?}"
    );
    assert!(
        args.iter().any(|a| a == "--remote-debugging-port=0"),
        "读取 localStorage 依赖远程调试端口，不能丢：{args:?}"
    );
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
    let dir = std::env::temp_dir().join(format!("timerbox_launch_guard_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let err = launch(&LaunchOptions {
        profile_dir: &dir,
        headless: true,
        user_agent: None,
        no_proxy: false,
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
