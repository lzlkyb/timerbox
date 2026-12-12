//! 开发与诊断用的环境变量开关。
//!
//! 这些开关能把更新清单指向别处、把「浏览器」换成任意可执行文件、让后台流程露出
//! 窗口。它们只该存在于开发环境：留在发布版里等于多出几条不该有的代码路径，
//! 本机任何一个能改环境变量的东西都能走到 —— 比如让「启动浏览器」去启动别的程序。
//! 所以发布版一律当作没设；要排查问题用 debug 构建。
//!
//! 唯一的例外是更新清单地址的覆盖（[`endpoint_override`]）：诊断入口也认它。
//! CI 的冒烟验证只能拿发布版产物来跑，发布版一概不认的话那一步就名存实亡。
//!
//! 测试开关（`TIMERBOX_BROWSER_TESTS`、`TIMERBOX_REAL_SITE`）不在此列：
//! 测试本来就跑在 debug 构建上，且它们的语义是「显式同意」，不是配置。

/// 诊断入口的命令行参数：走一遍完整的更新链路然后退出，不进界面、不安装。
pub(crate) const VERIFY_CHANNEL_ARG: &str = "--verify-update-channel";

/// 这个进程是不是在跑诊断入口。
pub(crate) fn verifying_channel() -> bool {
    // 用 `args_os`：`args()` 遇到不是合法 UTF-8 的参数会 panic
    std::env::args_os().any(|a| a == VERIFY_CHANNEL_ARG)
}

/// 读一个仅调试构建生效的环境变量；空串（或全是空白）视为没设。
pub(crate) fn debug_env(name: &str) -> Option<String> {
    if !cfg!(debug_assertions) {
        return None;
    }
    non_blank(std::env::var(name).ok())
}

/// 更新清单地址的联调覆盖（`TIMERBOX_UPDATE_ENDPOINT`）。
///
/// 只有 debug 构建和诊断入口认。诊断入口本身就是「显式同意去走一遍链路」：
/// 它只下载到临时目录、验签、清理、退出，不安装，改了这个地址也多不出什么。
/// 正常启动的发布版不认：清单地址只能是写死的那几个端点。
pub(crate) fn endpoint_override() -> Option<String> {
    if !override_allowed(cfg!(debug_assertions), verifying_channel()) {
        return None;
    }
    non_blank(std::env::var("TIMERBOX_UPDATE_ENDPOINT").ok())
}

fn override_allowed(debug: bool, verifying: bool) -> bool {
    debug || verifying
}

/// 空串（或全是空白）视为没设：`VAR=` 与没设这个变量是同一个意思。
fn non_blank(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 只测纯函数那一半。不在测试里改环境变量：edition 2024 里 `set_var` 是 unsafe
    /// （别的线程可能正在读），而「发布版一律 None」由 `cfg!` 保证，`cargo test --release`
    /// 会走到另一半。
    #[test]
    fn blank_values_count_as_unset() {
        assert_eq!(non_blank(None), None);
        assert_eq!(non_blank(Some(String::new())), None);
        assert_eq!(non_blank(Some("   ".into())), None, "全是空白等于没设");
        assert_eq!(
            non_blank(Some(" value ".into())).as_deref(),
            Some(" value ")
        );
        assert_eq!(
            non_blank(Some("0".into())).as_deref(),
            Some("0"),
            "0 是有意义的值"
        );
    }

    #[test]
    fn endpoint_override_is_for_debug_builds_and_the_diagnostic_entry_only() {
        assert!(override_allowed(true, false), "debug 构建联调时认");
        assert!(
            override_allowed(false, true),
            "CI 的冒烟验证拿发布版产物跑诊断入口，也要认"
        );
        assert!(
            !override_allowed(false, false),
            "正常启动的发布版不认：清单地址不能被环境变量改指"
        );
    }

    /// 测试进程自己没带诊断参数，不会被当成诊断入口。
    #[test]
    fn a_test_process_is_not_the_diagnostic_entry() {
        assert!(!verifying_channel());
    }
}
