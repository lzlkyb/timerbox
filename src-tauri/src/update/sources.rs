//! 更新源与清单检查，以及安装包下载地址的派生与排序。
//!
//! ## 为什么要有多个源
//!
//! 发布产物在 GitHub Release 上，国内直连经常几十 KB/s，而更新清单（`updater.json`，
//! 几 KB）本身很快，慢的是后面的安装包。所以清单要多查几个地方，谁能给出**更新**
//! 的版本就用谁。
//!
//! ## 清单多源 ≠ 下载多源
//!
//! 这两件事容易混。清单（几 KB）从哪拿都行，谁新用谁；但**安装包的下载地址是清单里
//! 写死的**，如果清单里只写了 GitHub 直连，那清单查得再快也没用 —— 包还是从最慢的
//! 那条路走。
//!
//! 所以这里还要做第二件事：把清单里的官方下载 URL **派生**成同一份字节的其他官方地址。
//! 同一个 Release 下 `github.com/...`、`gh-proxy.com/https://github.com/...`、
//! `gitee.com/...` 三处发布的是同一份签名字节，但速度能差 46 倍（见 `official_source_rank`
//! 的注释）。派生出来交给 `race` 去竞速，才有「换源」的可能。
//!
//! 私有端点（自定义更新服务器）不派生、不排序：它自己决定下载地址，我们不该替它猜。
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

fn updater(
    app: &tauri::AppHandle,
    endpoint: Option<Url>,
    verify_current: bool,
) -> Result<Updater, String> {
    let mut builder = app.updater_builder().timeout(CHECK_TIMEOUT);
    // 只供不安装的诊断路径验当前发布包；不伪造清单版本，不跳过任何签名检查。
    if verify_current {
        builder = builder.version_comparator(|_, _| true);
    }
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

/// 清单地址列表。优先级：环境变量（联调用，仅 debug 构建与诊断入口认）>
/// Gitee 镜像 > tauri.conf.json 里的。
///
/// 环境变量里给的是**完整的清单 URL**（如 `http://127.0.0.1:8899/updater.json`），
/// 不是目录前缀。之前按目录拼接会得到 `http://host/`，请求直接打空路径 —— 这一点
/// 在本地联调时暴露过：日志里 `error sending request for url (http://127.0.0.1:8899/)`。
/// 正常启动的发布版不认这个变量（见 `diag`）：清单地址只能是写死的那几个端点。
fn manifest_endpoints(app: &tauri::AppHandle) -> Result<(Vec<Url>, bool), String> {
    let custom = crate::diag::endpoint_override().unwrap_or_default();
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
    check_all_with_origin(app).await.map(|(updates, _)| updates)
}

/// 同 `check_all`，另告诉调用方「这些清单是不是来自自定义端点」。
///
/// 下载阶段需要这个信息：自定义端点自己决定下载地址，不能替它派生镜像、也不该按
/// 我们的官方速度表排序。
pub async fn check_all_with_origin(
    app: &tauri::AppHandle,
) -> Result<(Vec<Update>, bool), CheckError> {
    check_all_inner(app, false).await
}

pub(super) async fn check_for_verification(
    app: &tauri::AppHandle,
) -> Result<(Vec<Update>, bool), CheckError> {
    check_all_inner(app, true).await
}

async fn check_all_inner(
    app: &tauri::AppHandle,
    verify_current: bool,
) -> Result<(Vec<Update>, bool), CheckError> {
    let (endpoints, custom) = manifest_endpoints(app).map_err(|e| (e, "config"))?;

    // 并发而不是串行：串行会让最慢的源决定总时长，而清单检查在启动路径上
    let futures: Vec<_> = endpoints
        .into_iter()
        .map(|endpoint| {
            let app = app.clone();
            async move {
                let u = updater(&app, Some(endpoint), verify_current).map_err(|e| (e, "config"))?;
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
            _ => Ok((Vec::new(), custom)),
        };
    }

    updates.sort_by(|a, b| version_cmp(&b.version, &a.version));
    Ok((updates, custom))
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

/// 官方下载地址的速度优先级，数字越小越先试。
///
/// ## 这个顺序不是猜的
///
/// 2026-12-11 在本机实测同一个 Release 的三条官方地址（同一份签名字节，同一个 3.2MB 包）：
///
/// | 地址 | 实测速度 |
/// |---|---|
/// | `gh-proxy.com/https://github.com/...` | 约 1.69 MB/s |
/// | `gitee.com/.../releases/download/...` | 约 36 KB/s（且忽略 Range，续传失效） |
/// | `github.com/...` 直连 | 约 3.9 KB/s |
///
/// 差距 46 倍。慢源一旦排第一就会吃光整个下载预算，后面的快源根本轮不上 ——
/// 所以顺序必须写死在客户端里，不能指望清单的字段顺序。
fn official_source_rank(url: &Url) -> u8 {
    let raw = url.as_str();
    if raw.starts_with(&format!(
        "https://gh-proxy.com/https://github.com/{GITHUB_REPOSITORY}/releases/download/"
    )) {
        0
    } else if raw.starts_with(&format!(
        "https://gitee.com/{GITEE_REPOSITORY}/releases/download/"
    )) {
        1
    } else if raw.starts_with(&format!(
        "https://github.com/{GITHUB_REPOSITORY}/releases/download/"
    )) {
        2
    } else {
        // 别的地址（自定义源、其他代理）不参与计划内的排序，排最后
        3
    }
}

/// 从一个官方下载 URL 派生出同一份字节的其他官方地址。
///
/// ## 为什么要校验「恰好两段路径」
///
/// Release 下载地址的形态是 `<base>/<tag>/<filename>`，`tag` 与 `filename` 恰好两段。
/// 只要多一段或少一段，就不是我们认得的形态（可能是别的仓库、或带查询参数的跳转），
/// 这时候硬拼出的 URL 打过去只会 404，白白吃掉竞速预算。所以形态不对就原样返回。
///
/// 带 query/fragment 的 URL 同样不派生：GitHub 的 `?download=1` 之类会让拼接结果不确定。
fn official_package_urls(url: &Url) -> Vec<Url> {
    let raw = url.as_str();
    let github = format!("https://github.com/{GITHUB_REPOSITORY}/releases/download/");
    let proxy = format!("https://gh-proxy.com/{github}");
    let gitee = format!("https://gitee.com/{GITEE_REPOSITORY}/releases/download/");
    // 从任一已知前缀后面切出 `<tag>/<filename>`
    let suffix = [gitee.as_str(), proxy.as_str(), github.as_str()]
        .into_iter()
        .find_map(|prefix| raw.strip_prefix(prefix));
    let Some(suffix) = suffix.filter(|value| {
        value.split('/').count() == 2 && url.query().is_none() && url.fragment().is_none()
    }) else {
        return vec![url.clone()];
    };
    // 保序去重：原始 URL 排第一（清单说它就是这里，先尊重它），再补其他官方地址
    std::iter::once(url.clone())
        .chain(
            [proxy, gitee, github]
                .into_iter()
                .filter_map(|base| Url::parse(&(base + suffix)).ok()),
        )
        .fold(Vec::new(), |mut urls, url| {
            if !urls.contains(&url) {
                urls.push(url);
            }
            urls
        })
}

/// 把「清单检查结果」展开成「可以逐个尝试的下载源」。
///
/// 两轮：先放清单里写死的 URL（保证所有版本都有源），再补派生出来的等价官方地址
/// （用来提速）。自定义端点只做第一轮。
pub fn download_candidates(updates: Vec<Update>, custom: bool) -> Vec<Update> {
    let mut sources: Vec<Update> = Vec::new();
    for (add_alternates, candidate) in [false, true]
        .into_iter()
        .flat_map(|alternates| updates.iter().map(move |update| (alternates, update)))
    {
        // 自定义端点自己决定下载地址，派生等价地址等于替它猜
        if add_alternates && custom {
            break;
        }
        let urls = if add_alternates {
            official_package_urls(&candidate.download_url)
        } else {
            vec![candidate.download_url.clone()]
        };
        for url in urls {
            // 同一份字节的同一地址不要重复排队；签名不同的才算不同源
            if sources
                .iter()
                .any(|source| source.download_url == url && source.signature == candidate.signature)
            {
                continue;
            }
            let mut update = candidate.clone();
            update.download_url = url;
            sources.push(update);
        }
    }
    if !custom {
        // 稳定排序：同 rank 内保持清单给的顺序
        sources.sort_by_key(|source| official_source_rank(&source.download_url));
    }
    sources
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

    #[test]
    fn fast_proxy_is_ranked_before_gitee_and_github() {
        // 顺序来自实测：gh-proxy 1.69MB/s > Gitee 36KB/s > GitHub 3.9KB/s。
        // 写反了就等于让最慢的源先吃掉整个预算，而且是静默的——功能「能用」，只是慢 46 倍。
        let direct = Url::parse(&format!(
            "https://github.com/{GITHUB_REPOSITORY}/releases/download/v0.3.0/timerbox.exe"
        ))
        .unwrap();
        let gitee = Url::parse(&format!(
            "https://gitee.com/{GITEE_REPOSITORY}/releases/download/v0.3.0/timerbox.exe"
        ))
        .unwrap();
        let proxy = Url::parse(&format!("https://gh-proxy.com/{direct}")).unwrap();
        let custom = Url::parse("https://mirror.example.com/timerbox.exe").unwrap();

        let mut urls = vec![custom.clone(), direct.clone(), gitee.clone(), proxy.clone()];
        urls.sort_by_key(official_source_rank);
        assert_eq!(urls, [proxy, gitee, direct, custom]);
    }

    #[test]
    fn derives_all_three_official_addresses_from_each_other() {
        let direct =
            format!("https://github.com/{GITHUB_REPOSITORY}/releases/download/v0.3.0/timerbox.exe");
        let proxy = format!("https://gh-proxy.com/{direct}");
        let gitee =
            format!("https://gitee.com/{GITEE_REPOSITORY}/releases/download/v0.3.0/timerbox.exe");
        // 从任意一个出发都应得到完整的三条
        for start in [&direct, &proxy, &gitee] {
            let urls = official_package_urls(&Url::parse(start).unwrap());
            assert_eq!(urls.len(), 3, "起点 {start} 派生不完整: {urls:?}");
            let raws: Vec<&str> = urls.iter().map(|u| u.as_str()).collect();
            assert!(raws.contains(&direct.as_str()));
            assert!(raws.contains(&proxy.as_str()));
            assert!(raws.contains(&gitee.as_str()));
        }
    }

    #[test]
    fn does_not_derive_from_foreign_or_malformed_urls() {
        // 别的仓库：硬拼只会 404，白吃预算
        let other =
            Url::parse("https://github.com/other/repo/releases/download/v1/app.exe").unwrap();
        assert_eq!(official_package_urls(&other), vec![other.clone()]);

        // 路径段数不对（缺 filename / 多一层目录）
        for raw in [
            format!("https://github.com/{GITHUB_REPOSITORY}/releases/download/v0.3.0"),
            format!("https://github.com/{GITHUB_REPOSITORY}/releases/download/v0.3.0/sub/x.exe"),
        ] {
            let url = Url::parse(&raw).unwrap();
            assert_eq!(official_package_urls(&url), vec![url.clone()], "{raw}");
        }

        // 带 query：拼接结果不确定，不派生
        let query = Url::parse(&format!(
            "https://github.com/{GITHUB_REPOSITORY}/releases/download/v0.3.0/x.exe?download=1"
        ))
        .unwrap();
        assert_eq!(official_package_urls(&query), vec![query.clone()]);
    }

    #[test]
    fn custom_endpoint_gets_no_derived_addresses() {
        // 自定义源的下载地址由它自己决定，替它派生等于猜
        let private = Url::parse("https://mirror.example.com/pkg/timerbox.exe").unwrap();
        assert_eq!(official_package_urls(&private), vec![private.clone()]);
    }

    #[test]
    fn download_candidates_actually_applies_the_rank() {
        // 守卫：防止有人删掉 download_candidates 里的 sort 而上面的 rank 单测照样绿
        // （断言通过 ≠ 断言接上了 —— 这个坑踩过）
        let src = include_str!("sources.rs");
        let body = src
            .split("pub fn download_candidates(")
            .nth(1)
            .expect("download_candidates 缺失")
            .split("\n#[cfg(test)]")
            .next()
            .expect("测试模块标记缺失");
        assert!(
            body.contains("official_source_rank"),
            "download_candidates 必须按实测速度排序，否则慢源排第一会吃光下载预算"
        );
        assert!(body.contains("custom"), "自定义端点必须跳过派生与排序");
    }

    /// 守卫：`dangerousInsecureTransportProtocol` 是为了让本地假服务器（http）能联调才打开的，
    /// 它会把插件自带的「端点必须 https」拦截关掉。那道门必须在这里补回来 ——
    /// 否则将来有人把清单地址写成 `http://` 不会有任何报错，用户就在明文通道上取清单。
    #[test]
    fn configured_endpoints_must_be_https() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).expect("配置解析失败");
        let urls = conf["plugins"]["updater"]["endpoints"]
            .as_array()
            .expect("缺少 plugins.updater.endpoints");
        assert!(!urls.is_empty(), "至少要有一个清单端点");
        for url in urls {
            let raw = url.as_str().expect("端点必须是字符串");
            assert!(
                raw.starts_with("https://"),
                "生产清单端点必须是 https（当前 {raw}）"
            );
        }
    }

    /// 守卫：安装包的签名里必须写明它是为哪个版本签的，且与清单声明的版本一致。
    ///
    /// 清单本身不带签名，单看它的 `version` 字段证明不了 `url` 与 `signature` 指向的
    /// 是哪一份发布 —— 把一个新版本号配到旧包的签名上就能拿旧包顶替。这道校验要
    /// 应用自己打开（插件默认关），README 里也写明了有它。
    #[test]
    fn signed_version_binding_stays_enabled() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).expect("配置解析失败");
        assert_eq!(
            conf["plugins"]["updater"]["requireSignedVersion"],
            serde_json::Value::Bool(true),
            "requireSignedVersion 必须保持开启：否则签名里的版本校验形同虚设"
        );
    }
}
