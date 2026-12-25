//! 品牌图标与少量同源静态资源。
//!
//! 为什么走路由而不是把图标内联进模板：`<link rel="icon">` 要一个稳定 URL；
//! 内联 data URI 会让每张页面多几百字节，而且换图要改模板。
//!
//! 为什么资源放在 `cloud/assets/` 而不是引用仓库根的 `public/`：Docker 的构建
//! 上下文只有 `cloud/`（见 `cloud/Dockerfile` 的 `COPY . .`），`include_bytes!`
//! 指到 crate 外面在镜像里就编不过。

use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;

/// 与桌面端 `public/timerbox.svg` 同一份标。`scripts/check-brand.mjs` 会比对
/// 两者字节一致 —— 网页端和安装包用两个不同的标是最难发现的那种不一致。
const FAVICON: &[u8] = include_bytes!("../../assets/timerbox.svg");
const PAIRING_COPY_SCRIPT: &str = include_str!("../../assets/pairing-copy.js");

pub async fn favicon() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "image/svg+xml; charset=utf-8"),
            // 图标不会变，改图会换文件名以外的内容，但一天足够让缓存自然过期
            (header::CACHE_CONTROL, "public, max-age=86400"),
        ],
        FAVICON,
    )
}

pub async fn pairing_copy_script() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "public, max-age=3600"),
        ],
        PAIRING_COPY_SCRIPT,
    )
}

pub async fn console_asset(
    axum::extract::Path(file): axum::extract::Path<String>,
) -> axum::response::Response {
    let asset: &[u8] = match file.as_str() {
        "avatar.png" => include_bytes!("../../assets/avatar.png"),
        "minimax.png" => include_bytes!("../../assets/minimax.png"),
        "modelscope.png" => include_bytes!("../../assets/modelscope.png"),
        "newapi.png" => include_bytes!("../../assets/newapi.png"),
        "toter.svg" => include_bytes!("../../assets/toter.svg"),
        "workbuddy.svg" => include_bytes!("../../assets/workbuddy.svg"),
        "xingchi.svg" => include_bytes!("../../assets/xingchi.svg"),
        "yue.png" => include_bytes!("../../assets/yue.png"),
        "zepp.png" => include_bytes!("../../assets/zepp.png"),
        "desk.js" => include_bytes!("../../assets/desk.js"),
        "shell.js" => include_bytes!("../../assets/shell.js"),
        "valley.js" => include_bytes!("../../assets/valley.js"),
        "yue.js" => include_bytes!("../../assets/yue.js"),
        "preferences.js" => include_bytes!("../../assets/preferences.js"),
        "icons.svg" => include_bytes!("../../assets/icons.svg"),
        _ => return axum::http::StatusCode::NOT_FOUND.into_response(),
    };
    let mime = if file.ends_with(".js") {
        "text/javascript; charset=utf-8"
    } else if file.ends_with(".svg") {
        "image/svg+xml"
    } else {
        "image/png"
    };
    (
        [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        asset,
    )
        .into_response()
}

// Safari 会先请求 bytes=0-1 探测视频。只处理单段，其他格式按完整资源返回。
pub async fn yue_video(
    axum::extract::Path(file): axum::extract::Path<String>,
    headers: HeaderMap,
) -> axum::response::Response {
    let bytes: &[u8] = match file.as_str() {
        "idle-loop.mp4" => include_bytes!("../../assets/yue/idle-loop.mp4"),
        "look-user.mp4" => include_bytes!("../../assets/yue/look-user.mp4"),
        "greet-wave.mp4" => include_bytes!("../../assets/yue/greet-wave.mp4"),
        "listen.mp4" => include_bytes!("../../assets/yue/listen.mp4"),
        "notice-card.mp4" => include_bytes!("../../assets/yue/notice-card.mp4"),
        "celebrate.mp4" => include_bytes!("../../assets/yue/celebrate.mp4"),
        "concerned.mp4" => include_bytes!("../../assets/yue/concerned.mp4"),
        "wait-confirm.mp4" => include_bytes!("../../assets/yue/wait-confirm.mp4"),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let len = bytes.len();
    let common = [
        (header::CONTENT_TYPE, "video/mp4"),
        (header::ACCEPT_RANGES, "bytes"),
        (header::CACHE_CONTROL, "public, max-age=86400"),
    ];
    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("bytes="))
        .and_then(|v| v.split_once('-'))
        .and_then(|(a, b)| {
            if a.is_empty() {
                return Some((len.saturating_sub(b.parse().ok()?), len - 1));
            }
            let end = if b.is_empty() {
                len - 1
            } else {
                b.parse::<usize>().ok()?.min(len - 1)
            };
            Some((a.parse().ok()?, end))
        });
    match range {
        None => (common, bytes).into_response(),
        Some((start, end)) if start <= end => (
            StatusCode::PARTIAL_CONTENT,
            common,
            [(header::CONTENT_RANGE, format!("bytes {start}-{end}/{len}"))],
            &bytes[start..=end],
        )
            .into_response(),
        _ => (
            StatusCode::RANGE_NOT_SATISFIABLE,
            [(header::CONTENT_RANGE, format!("bytes */{len}"))],
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn yue_video_supports_mobile_probes_and_seeking() {
        use axum::extract::Path;
        let file = || Path("idle-loop.mp4".to_string());
        let full = yue_video(file(), HeaderMap::new()).await;
        assert_eq!(full.status(), StatusCode::OK);
        assert_eq!(full.headers()[header::CONTENT_TYPE], "video/mp4");
        let bytes = axum::body::to_bytes(full.into_body(), 1024 * 1024)
            .await
            .unwrap();
        let n = bytes.len();
        for (range, start, end) in [
            ("0-1".to_string(), 0, 1),
            (format!("{}-", n - 5), n - 5, n - 1),
            ("-3".to_string(), n - 3, n - 1),
        ] {
            let mut h = HeaderMap::new();
            h.insert(header::RANGE, format!("bytes={range}").parse().unwrap());
            let res = yue_video(file(), h).await;
            assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT);
            assert_eq!(
                res.headers()[header::CONTENT_RANGE],
                format!("bytes {start}-{end}/{n}")
            );
            assert_eq!(
                axum::body::to_bytes(res.into_body(), n).await.unwrap(),
                &bytes[start..=end]
            );
        }
        let mut h = HeaderMap::new();
        h.insert(header::RANGE, format!("bytes={n}-").parse().unwrap());
        assert_eq!(
            yue_video(file(), h).await.status(),
            StatusCode::RANGE_NOT_SATISFIABLE
        );
        assert_eq!(
            yue_video(Path("missing.mp4".into()), HeaderMap::new())
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
    }

    #[test]
    fn favicon_is_the_brand_mark() {
        let svg = std::str::from_utf8(FAVICON).expect("favicon 必须是文本 svg");
        assert!(svg.starts_with("<svg"), "不是 svg：{svg}");
        // 标题里带品牌名：防止哪天被换成占位图或 Tauri 默认图标
        assert!(
            svg.contains("TimerBox — 回环 T"),
            "不是 TimerBox 的标：{svg}"
        );
    }
}
