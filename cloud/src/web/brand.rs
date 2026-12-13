//! 品牌图标与少量同源静态资源。
//!
//! 为什么走路由而不是把图标内联进模板：`<link rel="icon">` 要一个稳定 URL；
//! 内联 data URI 会让每张页面多几百字节，而且换图要改模板。
//!
//! 为什么资源放在 `cloud/assets/` 而不是引用仓库根的 `public/`：Docker 的构建
//! 上下文只有 `cloud/`（见 `cloud/Dockerfile` 的 `COPY . .`），`include_bytes!`
//! 指到 crate 外面在镜像里就编不过。

use axum::http::header;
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

#[cfg(test)]
mod tests {
    use super::*;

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
