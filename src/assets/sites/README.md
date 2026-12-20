# 站点官方标识

这些文件仅用于在界面中标识对应的服务，不改色、不拉伸。新增或替换图标时同步更新
`scripts/site-logos.json`（来源、抓取日期、sha256），并运行
`node scripts/refresh-site-logos.mjs --check` 校验。

| 文件 | 用于 | 来源 | 抓取日期 | 备注 |
|---|---|---|---|---|
| `workbuddy.svg` | WorkBuddy、WorkBuddy 国际版 | https://assets.workbuddy.cn/web/workbuddy/7071fd0eac114633426ae85b231d4cb923ebc049/assets/logo.svg | 2026-12-19 | 国际版 `download.codebuddy.ai/.../logo.svg` 字节相同 |
| `xingchi.svg` | 星驰 API | https://xingchiapi.com/logo.svg | 2026-12-19 | 站点浏览器标签实际使用的 Sub2API 标识 |
| `minimax.png` | MiniMax Code | https://filecdn.minimax.chat/public/58eca777-e31f-448a-9823-e2220e49b426.png | 2026-12-19 | MiniMax 官网 `og:image`，原图 300×300，缩放为 128×128 |
| `newapi.png` | AgentRouter | https://agentrouter.org/logo.png | 2026-12-19 | New API 默认 logo；外圈主色环 `#0064fa` |
| `modelscope.png` | 魔搭 ModelScope | https://www.modelscope.cn/favicon.ico | 2026-12-20 | 官网 favicon，128×128，紫色底方块笑脸 |
| `zepp.png` | Zepp Life 账号、刷步任务 | https://is1-ssl.mzstatic.com/image/thumb/Purple211/v4/fa/49/8d/fa498dba-e9d9-8a78-3b0c-4626585a110e/AppIcon-0-0-1x_U007emarketing-0-6-0-0-85-220.png/512x512bb.png | 2026-12-20 | App Store 官方图标（Zepp Life，trackId 938688461），512×512 PNG；旧图误用了 Zepp 公司的 Σ 标 |
| `toter.svg` | 肖恩 AI（Toter） | https://go.toter.me/brand/sean-ai-mark.svg | 2026-12-19 | 页面声明的 SVG favicon |

Apple App Store 的图标直链带版本 hash（路径中的 `v4/...`），开发者更新图标后旧路径可能失效。
刷新 `zepp.png` 时若下载失败，先用 `https://itunes.apple.com/search?term=Zepp%20Life&entity=software&country=cn`
取 `trackId` 为 938688461 那条的最新 `artworkUrl512`，把末尾的 `.jpg` 换成 `.png` 后作为新来源。

暂未取得官方标识的站点（AnyRouter、WONG、自定义站点）：界面回退到原有的线条图标，
不伪造徽标。AnyRouter 的 favicon 对脚本请求返回 307 循环，WONG 域名直连异常。
