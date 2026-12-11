//! 更新源与清单检查。
//!
//! ## 为什么要有多个源
//!
//! 发布产物在 GitHub Release 上，国内直连经常几十 KB/s，而更新清单（`updater.json`，
//! 几 KB）本身很快，慢的是后面的安装包。所以清单要多查几个地方，谁能给出**更新**
//! 的版本就用谁。
//!
//! ## 关键设计：**每个源独立判定**
//!
//! 一个健康但**过时**的源（镜像同步延迟）不能掩盖另一个源已经有的新版本。所以这里
//! 不是「第一个成功的赢」，而是「收集全部成功结果，取版本号最大的那个」。
//!
//! 反过来说：全部源都失败才算检查失败。任何一个源的成功回答都有意义——哪怕是
//! 「已是最新」，它也比另一个源报错更可信。

use std::time::Duration;

use tauri_plugin_updater::{Update, Updater, UpdaterExt};
use url::Url;

/// 仓库地址。改名/换仓库时只改这里。
pub const GITHUB_REPOSITORY: &str = "lzlkyb/timerbox";
/// Gitee 镜像（国内直连更快）。没有镜像时留空，逻辑会自动跳过。
pub const GITEE_REPOSITORY: &str = "lzul/timerbox";

/// 单次检查的超时。清单只有几 KB，60 秒等待纯属浪费用户时间。
const CHECK_TIMEOUT: Duration = Duration::from_secs(10);

/// 检查过程的错误，带一个分类码供前端做不同提示。
pub type CheckError = (String, &'static str);

fn updater(app: &tauri::AppHandle, endpoint: Option<Url>) -> Result<Updater, String> {
    let mut builder = app.updater_builder().timeout(CHECK_TIMEOUT);
    if let Some(endpoint) = endpoint {
        builder = builder
            .endpoints(vec![endpoint])
            .map_err(|e| e.to_string())?;
    }
    builder.build().map_err(|e| e.to_string())
}

/// 同一份清单只查一次（Rust 里的镜像地址与 tauri.conf.json 里配的可能是同一条）。
fn dedup_endpoints<'a>(urls: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let mut seen = std::collections::HashSet::new();
    urls.into_iter().filter(|u| seen.insert(*u)).collect()
}

/// 清单地址列表。优先级：环境变量（联调用）> Gitee 镜像 > tauri.conf.json 里的。
///
/// 环境变量里给的是**完整的清单 URL**（如 `http://127.0.0.1:8899/updater.json`），
/// 不是目录前缀。之前按目录拼接会得到 `http://host/`，请求直接打空路径 —— 这一点
/// 在本地联调时暴露过：日志里 `error sending request for url (http://127.0.0.1:8899/)`。
fn manifest_endpoints(app: &tauri::AppHandle) -> Result<(Vec<Url>, bool), String> {
    let custom = std::env::var("TIMERBOX_UPDATE_ENDPOINT").unwrap_or_default();
    let custom_urls: Vec<_> =
        dedup_endpoints(custom.split(',').map(str::trim).filter(|u| !u.is_empty()));
    if !custom_urls.is_empty() {
        return custom_urls
            .into_iter()
            .map(Url::parse)
            .collect::<Result<_, _>>()
            .map(|urls| (urls, true))
            .map_err(|e| format!("更新源配置无效: {e}"));
    }

    let mirror = if GITEE_REPOSITORY.is_empty() {
        None
    } else {
        Some(format!(
            "https://gitee.com/{GITEE_REPOSITORY}/raw/releases/latest/updater-gitee.json"
        ))
    };

    let config = &app.config().plugins.0;
    let configured = config
        .get("updater")
        .and_then(|c| c["endpoints"].as_array());

    let urls = dedup_endpoints(
        mirror
            .as_deref()
            .into_iter()
            .chain(configured.into_iter().flatten().filter_map(|v| v.as_str())),
    );
    if urls.is_empty() {
        return Err("未配置任何更新源".into());
    }
    urls.into_iter()
        .map(Url::parse)
        .collect::<Result<_, _>>()
        .map(|urls| (urls, false))
        .map_err(|e| format!("更新源配置无效: {e}"))
}

/// 错误分类：前端据此决定「重试」还是「提示配置问题」。
///
/// 变体名按 `tauri-plugin-updater 2.10` 的实际定义写，不要凭印象——
/// 这个 crate 在不同小版本里改过枚举，写错在编译期才暴露。
pub fn classify(err: &tauri_plugin_updater::Error) -> &'static str {
    use tauri_plugin_updater::Error;
    match err {
        Error::Reqwest(e) => {
            if e.is_timeout() {
                "timeout"
            } else if e.is_connect() {
                "network"
            } else {
                "http"
            }
        }
        Error::Network(_) => "network",
        Error::EmptyEndpoints => "config",
        // 清单结构问题：发布侧写错了 updater.json
        Error::Serialization(_) | Error::TargetNotFound(_) | Error::TargetsNotFound(_) => {
            "manifest"
        }
        // 签名/公钥问题：安装包被篡改，或 pubkey 配错
        Error::Minisign(_) | Error::Base64(_) | Error::SignatureUtf8(_) => "signature",
        Error::UnsupportedArch | Error::UnsupportedOs => "unsupported",
        _ => "unknown",
    }
}

/// 并发检查全部源，返回所有「有更新」的结果。
///
/// 排序规则：版本号降序，调用方取第一个即可。用自定义比较而不是比字符串——
/// `0.10.0` 必须大于 `0.9.0`，直接字符串比较会判错。
pub async fn check_all(app: &tauri::AppHandle) -> Result<Vec<Update>, CheckError> {
    let (endpoints, _custom) = manifest_endpoints(app).map_err(|e| (e, "config"))?;

    // 并发而不是串行：串行会让最慢的源决定总时长，而清单检查在启动路径上
    let futures: Vec<_> = endpoints
        .into_iter()
        .map(|endpoint| {
            let app = app.clone();
            async move {
                let u = updater(&app, Some(endpoint)).map_err(|e| (e, "config"))?;
                u.check().await.map_err(|e| (e.to_string(), classify(&e)))
            }
        })
        .collect();

    let results = futures_util::future::join_all(futures).await;

    let mut updates = Vec::new();
    let mut last_error: Option<CheckError> = None;
    let mut any_ok = false;
    for result in results {
        match result {
            Ok(Some(update)) => {
                any_ok = true;
                updates.push(update);
            }
            // 成功但没有新版本：这个源是健康的，不算失败
            Ok(None) => any_ok = true,
            Err(e) => {
                if last_error.is_none() {
                    last_error = Some(e);
                }
            }
        }
    }

    if updates.is_empty() {
        // 一个源都没成功 = 真的检查失败（通常是断网）。
        // 只要有源成功说「已是最新」，就应当报「无更新」——报错的可能只是镜像挂了，
        // 不该因为它让用户以为整个更新功能坏了。
        return match (any_ok, last_error) {
            (false, Some(e)) => Err(e),
            _ => Ok(Vec::new()),
        };
    }

    updates.sort_by(|a, b| version_cmp(&b.version, &a.version));
    Ok(updates)
}

/// 语义化版本比较，只处理 `MAJOR.MINOR.PATCH[-pre]`。
///
/// 不引 semver crate：更新清单里的版本号由我们自己发版脚本生成，格式可控。
/// 但**必须按数字比**，字符串比较会把 0.10.0 判成小于 0.9.0，导致新版本永远
/// 检测不到 —— 这类 bug 在上线前完全看不出来。
pub fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    fn parts(v: &str) -> (u64, u64, u64, bool) {
        let (core, pre) = match v.split_once('-') {
            Some((c, p)) => (c, !p.is_empty()),
            None => (v, false),
        };
        let mut it = core
            .split('.')
            .map(|s| s.trim().parse::<u64>().unwrap_or(0));
        (
            it.next().unwrap_or(0),
            it.next().unwrap_or(0),
            it.next().unwrap_or(0),
            pre,
        )
    }
    let (a1, a2, a3, apre) = parts(a);
    let (b1, b2, b3, bpre) = parts(b);
    (a1, a2, a3)
        .cmp(&(b1, b2, b3))
        // 同版本号时，带预发布标记的更低：1.0.0-beta < 1.0.0。
        // 注意方向：`apre=true` 表示「有预发布标记」，所以要把 true 排在 false 前面。
        .then_with(|| bpre.cmp(&apre))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    #[test]
    fn version_compares_numerically_not_lexically() {
        // 字符串比较会把 "0.10.0" < "0.9.0"，那样新版本永远检测不到
        assert_eq!(version_cmp("0.10.0", "0.9.0"), Ordering::Greater);
        assert_eq!(version_cmp("1.0.0", "0.99.99"), Ordering::Greater);
        assert_eq!(version_cmp("0.2.0", "0.2.0"), Ordering::Equal);
    }

    #[test]
    fn prerelease_is_older_than_release() {
        assert_eq!(version_cmp("1.0.0-beta", "1.0.0"), Ordering::Less);
        assert_eq!(version_cmp("1.0.0", "1.0.0-beta"), Ordering::Greater);
    }

    #[test]
    fn malformed_version_does_not_panic() {
        // 清单可能被写坏；解析失败应当成 0 而不是崩溃
        assert_eq!(version_cmp("", "0.0.0"), Ordering::Equal);
        assert_eq!(version_cmp("abc", "0.0.0"), Ordering::Equal);
        assert_eq!(version_cmp("1", "1.0.0"), Ordering::Equal);
    }

    #[test]
    fn dedup_keeps_first_occurrence_order() {
        // 保序很重要：Gitee 镜像要排第一（国内更快）
        let got = dedup_endpoints(["a", "b", "a", "c", "b"]);
        assert_eq!(got, vec!["a", "b", "c"]);
    }
}
