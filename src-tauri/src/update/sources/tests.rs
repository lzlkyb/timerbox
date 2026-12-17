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
    let other = Url::parse("https://github.com/other/repo/releases/download/v1/app.exe").unwrap();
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
    let src = include_str!("mod.rs");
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

/// 守卫：插件自带的「端点必须 https」拦截不能被生产配置关掉。
///
/// 只有 `--verify-update-channel` 诊断入口会在进程内临时打开
/// `dangerousInsecureTransportProtocol`（拿回环 http 假服务器跑 CI 冒烟，见
/// `lib.rs::app_context`）。配置文件里必须保持关闭，否则将来有人把清单地址写成
/// `http://` 在发布版里不会有任何报错，用户就在明文通道上取清单。
#[test]
fn configured_endpoints_must_be_https() {
    let conf: serde_json::Value =
        serde_json::from_str(include_str!("../../../tauri.conf.json")).expect("配置解析失败");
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
    assert_ne!(
        conf["plugins"]["updater"]["dangerousInsecureTransportProtocol"],
        serde_json::Value::Bool(true),
        "生产配置不能打开 dangerousInsecureTransportProtocol（它只允许在诊断入口进程内临时打开）"
    );
}

/// 守卫：安装包的签名里必须写明它是为哪个版本签的，且与清单声明的版本一致。
///
/// 清单本身不带签名，单看它的 `version` 字段证明不了 `url` 与 `signature` 指向的
/// 是哪一份发布 —— 把一个新版本号配到旧包的签名上就能拿旧包顶替。这道校验要
/// 应用自己打开（插件默认关），README 里也写明了有它。
#[test]
fn signed_version_binding_stays_enabled() {
    let conf: serde_json::Value =
        serde_json::from_str(include_str!("../../../tauri.conf.json")).expect("配置解析失败");
    assert_eq!(
        conf["plugins"]["updater"]["requireSignedVersion"],
        serde_json::Value::Bool(true),
        "requireSignedVersion 必须保持开启：否则签名里的版本校验形同虚设"
    );
}

/// macOS 版默认不发：新清单里只有 windows-x86_64 条目，mac 客户端读同一份清单
/// 会拿到 TargetNotFound(s)。那是「这个平台这次没有新包」，不是清单写坏了 ——
/// 必须按无更新处理，否则 mac 用户的关于页会一直显示「检查更新失败」。
#[test]
fn missing_platform_entry_is_not_a_broken_manifest() {
    use tauri_plugin_updater::Error;
    assert!(is_platform_missing(&Error::TargetNotFound(
        "darwin-aarch64".into()
    )));
    assert!(is_platform_missing(&Error::TargetsNotFound(vec![
        "darwin-aarch64".into()
    ])));
    assert!(!is_platform_missing(&Error::EmptyEndpoints));
    assert!(!is_platform_missing(&Error::UnsupportedArch));
    // 仍然是 manifest 分类，供「清单真的坏了」的其它地方继续区分
    assert_eq!(
        classify(&Error::TargetNotFound("darwin-aarch64".into())),
        "manifest"
    );
}
