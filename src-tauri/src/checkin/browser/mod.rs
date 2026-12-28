//! 应用管理的独立浏览器执行器。
//!
//! 分层：
//! - [`ws`]：环回 WebSocket 客户端；
//! - [`launch`]：找到并启动系统里的 Edge / Chrome，发现调试端口；
//! - [`cdp`]：DevTools 协议的同步客户端（命令/响应/事件队列）；
//! - [`flow`]：页面流程 —— 导航守卫、回执捕获、弹窗接管、点击与脚本执行。
//!
//! 每个站点授权一个隔离的配置目录。续登所需的站点与授权来源会话就保存在那里，
//! 由 Chromium 按当前 Windows 用户加密；本模块只负责「用它启动浏览器、用完关掉」。

pub mod cdp;
pub mod flow;
pub mod launch;
pub mod ws;

use anyhow::{Context, Result};
use serde_json::json;
use std::time::Duration;

pub use cdp::{Cdp, Event};
pub use flow::{ApiHit, Click, Flow, Interactive, Obs, Point, TargetKind};
pub use launch::LaunchOptions;
use launch::{BrowserProcess, launch};

/// 诊断时可用 `TIMERBOX_BROWSER_HEADED=1` 让自动执行也显示窗口
/// （仅 debug 构建生效，见 `diag`）。
pub fn headed_override() -> bool {
    crate::diag::debug_env("TIMERBOX_BROWSER_HEADED").is_some_and(|v| v.trim() != "0")
}

/// 端到端测试是否显式启用了浏览器（`TIMERBOX_BROWSER_TESTS=1`）。
///
/// 测试里一律不准悄悄启动浏览器：那会拉起真实浏览器、打开真实站点，又慢又不可重复。
/// 单元测试靠模拟数据覆盖逻辑，只有显式启用的端到端测试才真的开浏览器。
///
/// 不加 `#[cfg(test)]`：生产代码也要读它——判断要不要绕过系统代理（见
/// `adapter::launch_options`）。只读一个环境变量，留在正式构建里没有代价。
pub(crate) fn browser_tests_enabled() -> bool {
    std::env::var("TIMERBOX_BROWSER_TESTS").is_ok_and(|v| !v.is_empty() && v != "0")
}

/// 主进程正常退出之后，再等子进程收尾的上限。
///
/// Chromium 的 renderer / GPU / utility 子进程退出有先有后。它们还在写配置目录时
/// 用同一个目录再开一次浏览器会直接失败（`RESULT_CODE_PROFILE_IN_USE`，退出码 21）。
/// 给 3 秒：正常机器上远用不到，卡住的进程也不值得再等。
const SETTLE_AFTER_EXIT: Duration = Duration::from_secs(3);

/// 站点授权对应的隔离配置目录。连接 id 只允许字母、数字和连字符，
/// 不可能拼出 `..` 或路径分隔符。
pub fn profile_dir(data_dir: &std::path::Path, conn_id: &str) -> std::path::PathBuf {
    let safe: String = conn_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    data_dir.join("browser").join(if safe.is_empty() {
        "invalid".to_string()
    } else {
        safe
    })
}

/// 撤销授权：删掉隔离配置目录，里面的站点与授权来源会话一并消失。
///
/// 浏览器刚退出时个别文件可能还被占着（Chromium 的一组子进程退出有先有后）。
/// 遇到「正在被另一个进程使用」就稍等再试，而不是把一次瞬时占用报成失败 ——
/// 失败对用户意味着「授权解除了，但会话还留在磁盘上」，不能因为差几十毫秒就吓人。
pub fn remove_profile(data_dir: &std::path::Path, conn_id: &str) -> std::io::Result<()> {
    remove_profile_with(
        &profile_dir(data_dir, conn_id),
        10,
        Duration::from_millis(200),
    )
}

/// 删掉一整棵目录，遇到「还被占用」就退让重试。
///
/// 端到端的沙箱目录（数据目录 + 隔离的浏览器配置）也走这里：浏览器刚退出时
/// 目录里的文件还被占着一小会儿，`remove_dir_all` 一次性调用会失败，而失败若被
/// 忽略，每轮就留下几十兆垃圾 —— 攒够之后磁盘与目录扫描明显变慢，后面的用例
/// 跟着超时。撤销授权同样是这个道理（见 [`remove_profile`]）。
pub fn remove_tree_with_retry(dir: &std::path::Path) -> std::io::Result<()> {
    remove_profile_with(dir, 10, Duration::from_millis(200))
}

fn remove_profile_with(
    dir: &std::path::Path,
    attempts: usize,
    wait: Duration,
) -> std::io::Result<()> {
    for attempt in 0..attempts {
        match std::fs::remove_dir_all(dir) {
            // 已经不存在了，目的达到
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Ok(()) => return Ok(()),
            Err(error) => {
                // 只有「被占用」值得等：ERROR_SHARING_VIOLATION(32) / ERROR_LOCK_VIOLATION(33)。
                // 别的错误（权限不足、路径不是目录）重试多少次都一样。
                let in_use = error
                    .raw_os_error()
                    .is_some_and(|code| matches!(code, 32 | 33));
                if !in_use || attempt + 1 == attempts {
                    return Err(error);
                }
                std::thread::sleep(wait);
            }
        }
    }
    // 循环里每次要么返回要么重试，走不到这里；给类型系统一个交代
    Err(std::io::Error::other("删除浏览器配置目录失败"))
}

pub struct Browser {
    pub cdp: Cdp,
    proc: BrowserProcess,
}

impl Browser {
    pub fn open(opts: &LaunchOptions) -> Result<Self> {
        Self::connect(launch(opts)?)
    }

    /// 调用方会删除整个临时目录，允许在启动失败时换浏览器并使用新目录。
    pub fn open_temporary(opts: &LaunchOptions) -> Result<Self> {
        #[cfg(windows)]
        return Self::connect(launch::launch_temporary(opts)?);
        #[cfg(not(windows))]
        Self::open(opts)
    }

    fn connect(proc: BrowserProcess) -> Result<Self> {
        let mut cdp = Cdp::connect(&proc.ws_url, Duration::from_secs(10))?;
        cdp.call(
            None,
            "Browser.getVersion",
            json!({}),
            Duration::from_secs(10),
        )
        .context("浏览器没有响应调试连接")?;
        // 这个浏览器只用来登录和签到，不该往用户的「下载」目录里落任何文件。
        // 无头模式下 Chromium 不弹任何确认就直接存盘：页面（或被劫持的中间层）
        // 触发一个下载，用户完全不会知道。
        if let Err(error) = cdp.call(
            None,
            "Browser.setDownloadBehavior",
            json!({ "behavior": "deny" }),
            Duration::from_secs(10),
        ) {
            log::warn!("无法禁用浏览器下载（不影响签到）: {error}");
        }
        Ok(Self { cdp, proc })
    }

    /// 取主标签页的（会话 id，目标 id），没有空白页就新建一个。
    pub fn main_page(&mut self) -> Result<(String, String)> {
        main_page(&mut self.cdp)
    }
    /// 关闭浏览器。先让它自己退出（把 Cookie 写回配置目录），超时再结束进程树。
    ///
    /// 主进程退出**不等于**整棵进程树都停了：Chromium 的 renderer / GPU /
    /// utility 子进程退出有先有后，它们还在写配置目录时，下一次用同一个目录
    /// 打开浏览器会立刻失败（Chromium 的 `RESULT_CODE_PROFILE_IN_USE`，退出码 21）。
    /// 端到端里同一个用例会连续开关浏览器，正好踩中这个窗口。
    /// 所以在主进程退出之后**再给一小段静默期**，仍然活着才动手清掉。
    pub fn close(mut self) {
        self.cdp.send(None, "Browser.close", json!({}));
        // Browser.close 之后浏览器不会再回响应，以进程退出为准
        if !self.proc.wait_exit(Duration::from_secs(8)) {
            log::warn!("浏览器未在 8 秒内自行退出，结束进程树");
            self.proc.kill_tree();
            return;
        }
        // 主进程已正常退出（Cookie 已写完）。子进程退出有先有后，等它们真的停干净；
        // 还活着的才是卡住了，那时才动手清 —— 早了会打断落盘。
        if !self.proc.wait_fully_stopped(SETTLE_AFTER_EXIT) {
            log::warn!("浏览器子进程在主进程退出后仍未结束，清掉进程树");
            self.proc.kill_tree();
        }
    }
}

pub fn main_page(cdp: &mut Cdp) -> Result<(String, String)> {
    let targets = cdp.call(
        None,
        "Target.getTargets",
        json!({}),
        Duration::from_secs(10),
    )?;
    let blank = targets["targetInfos"]
        .as_array()
        .and_then(|a| {
            a.iter()
                .find(|t| t["type"] == "page" && t["url"] == "about:blank")
        })
        .and_then(|t| t["targetId"].as_str())
        .map(str::to_string);
    let target_id = match blank {
        Some(id) => id,
        None => {
            let created = cdp.call(
                None,
                "Target.createTarget",
                json!({ "url": "about:blank" }),
                Duration::from_secs(10),
            )?;
            created["targetId"]
                .as_str()
                .context("浏览器没有返回新标签页")?
                .to_string()
        }
    };
    let attached = cdp.call(
        None,
        "Target.attachToTarget",
        json!({ "targetId": target_id, "flatten": true }),
        Duration::from_secs(10),
    )?;
    let session = attached["sessionId"]
        .as_str()
        .context("浏览器没有返回标签页会话")?
        .to_string();
    Ok((session, target_id))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// 目录里的文件被占着时（浏览器还没放手）要重试，等它放开了再删；
    /// 一直占着就报错，让调用方能如实告诉用户「会话还留在磁盘上」。
    #[test]
    fn removing_a_profile_waits_for_files_to_be_released() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = std::env::temp_dir().join(format!("timerbox_rmprofile_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("Default")).unwrap();
        std::fs::write(dir.join("Default").join("Cookies"), b"session").unwrap();

        // 以「不许别人删」的方式占住文件
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(dir.join("Default").join("Cookies"))
            .unwrap();
        let error = remove_profile_with(&dir, 3, Duration::from_millis(20))
            .expect_err("被占着时不应删成功");
        assert!(
            error
                .raw_os_error()
                .is_some_and(|code| matches!(code, 32 | 33)),
            "应是因为文件被占用而失败: {error}"
        );

        drop(held);
        remove_profile_with(&dir, 3, Duration::from_millis(20)).expect("放开后应能删掉");
        assert!(!dir.exists());
    }

    /// 目录本来就不在（从没绑定过，或上一次已经删掉）：不算失败。
    #[test]
    fn removing_a_missing_profile_is_not_an_error() {
        let dir = std::env::temp_dir().join("timerbox_rmprofile_absent");
        assert_eq!(
            std::fs::remove_dir_all(&dir).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
        remove_profile_with(&dir, 3, Duration::from_millis(1)).expect("不存在等于已删除");
    }
}
