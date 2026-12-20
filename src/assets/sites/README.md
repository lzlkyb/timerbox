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
| `zepp.png` | Zepp Life 账号、刷步任务 | https://cdn.prod.website-files.com/607dba2ba33a21df7ea89f70/653f8134f29fc491d212f77d_Group%202161.png | 2026-12-19 | Zepp 官网 apple-touch-icon，256×256 |
| `toter.svg` | 肖恩 AI（Toter） | https://go.toter.me/brand/sean-ai-mark.svg | 2026-12-19 | 页面声明的 SVG favicon |

暂未取得官方标识的站点（AnyRouter、WONG、自定义站点）：界面回退到原有的线条图标，
不伪造徽标。AnyRouter 的 favicon 对脚本请求返回 307 循环，WONG 域名直连异常。
