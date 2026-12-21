# 云端入口会员等级徽章设计稿

入口：[../cloud-badge.html](../cloud-badge.html)（单文件，直接双击打开，不需要起服务）。

复用当前项目的 `src/tokens.css`、`src/styles/base.css`、`src/styles/pages.css`、`src/App/views/membership.css` 和 `src/App/views/tier-badge.css` 的真实类名与变量。

> **已接入真实代码**：`.cloud-tier` / `.cloud-tier-dot` / `.tier-emblem` 这套档位徽章样式现在由 `src/App/views/tier-badge.css` 提供，本目录不再维护副本；`build.mjs` 直接读源码那份，设计稿与软件用同一套样式。判定逻辑在 `src/App/views/membershipModel.ts` 的 `membershipBadge` / `tierArt` / `membershipActive`，组件在 `src/App/views/TierBadge.tsx`。

## 要评审的内容

| 区域 | 说明 |
| --- | --- |
| A 档位阶梯 | 六个档位一张图看全：在售四档的颜色、材质、图标，历史两档统一中性灰置灰；每档含 36px 会员卡徽章方块与顶栏胶囊 |
| B 实时顶栏预览 | 点场景按钮切换 10 种状态（未登录 / Free / 到期 / 六档 / 已暂停），可叠加未读红点与「当前停在云端页」 |
| C 会员卡延伸 | 同一套档位变量换尺寸复用在会员卡 36px 徽章方块上 |
| D 720px 压测 | 窗口最小宽度下用 邀请版（原 Legacy Invite）验证顶栏保持单行，页面上有实时测量数字 |
| E 规则速查 | 每档显示条件、视觉、title / aria-label |
| F 参考了什么 | QQ 大会员、网易云黑胶、优设「徽章三要素」、Lockup 徽章体系、会员卡片色域 |
| G 实现口径与取舍 | 纯函数、断点、可访问性、对比度、不改数据口径、不打扰 |

## 档位阶梯（与云端 `Tier::rank` 对齐）

| 档位 | 视觉 | 图标 |
| --- | --- | --- |
| Starter 轻享版 | 冷钢蓝平涂 | 无（入门档做减法） |
| Plus 个人版 | 品牌琥珀平涂 | 皇冠 |
| Pro 畅享版 | 金橙渐变 + 顶部内高光 | 宝石 |
| Max 专业版 | 黑金石墨渐变 + 内高光 | 星芒 |
| Legacy Pro 历史 Pro | 中性灰置灰，徽标显示 `Pro` | 无 |
| Legacy Invite 历史邀请档 | 中性灰置灰，徽标显示 `邀请版` | 无 |

`max-width: 979px` 时胶囊降级成叠在云图标右上角的 11px 角标（零宽占用），保证 720px 最小窗口不把顶栏导航挤成两行；≥980px 恢复文字胶囊。

## 构建与验收

```powershell
node design-prototype/cloud-badge/build.mjs
```

`build.mjs` 读 `src/App/views/tier-badge.css`、真实应用 CSS 和 `lucide-react` 的图标 path，把 `template.html` 打成单文件 `../cloud-badge.html`。

已实测（Edge CDP，1280 / 1100 / 920 / 780 / 600 / 390 宽，浅 / 深两套主题）：

- 页面无横向溢出（规则表在小屏走容器内横向滚动）；
- 各档胶囊在阶梯卡里不超出舞台；720px 框单行不溢出（品牌与导航间隙 8px、导航与右侧间隙 8px、右侧整组 257px）；
- 真实 CSS 探针扫描 720–1280px：接入真实顶栏后各档在 ≥740px 保持单行、720px 只有「带未读红点 + 当前页」会换行（与无徽标基线同样换行，属既有约束，徽章不新增换行）；
- 所有档位文字对底色对比度最低 5.16:1（深色 Pro 渐变亮端）；历史档灰色标签浅色 5.50:1、深色 6.92:1，满足 WCAG AA。

注意：稿里只有展示与演示交互，不连接后端，也不读写存储。
