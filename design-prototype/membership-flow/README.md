# 会员体系界面设计稿

入口：[../membership.html](../membership.html)（单文件，直接双击即可打开，不需要起服务）。

它直接复用当前项目的 `src/tokens.css`、`src/App.css`、`src/App/views/secondary.css` 和真实组件类名（`.topbar`、`.workspace-nav`、`.cloud-account-strip`、`.cloud-section-nav`、`.cloud-stat-grid`、`.cloud-list-row`、`.cloud-admin-nav`、`.cloud-admin-form`、`.notice-banner`、`.location-dialog` 等），只新增 `.membership-*` 前缀的样式。目标是让第四刀接到 `src/App/views/` 时，这个稿子的结构和类名能被原样搬过去。

只有会员相关区域是新设计：云端中心顶部一条「设计稿预览 · 切换场景」是**演示用控件**（接入真实 UI 时不带），下面才是要评审的内容。

## 要评审的内容

| 区域 | 位置 | 说明 |
| --- | --- | --- |
| 首发/到期站内通知条 | 云端中心顶部 | 复用 `.notice-banner`；可看全部通知或「知道了」收起，收起后仍留在通知记录 |
| 会员卡片 | 概览分区 | 英文主名 + 中文副标题（`Plus · 个人版`）、状态、到期日、来源、还剩天数、四个额度指标、订单/通知入口；到期前 7 天变黄提示条 |
| 套餐比较 | 点「续费 / 升级」展开 | 5 档（Free/Starter/Plus/Pro/Max）+ 月/季/半年/年四周期切换；首购价标在月付上；价格全部按 `cloud/src/billing.rs::period_price_cents` 同一取整规则算 |
| 支付弹窗 | 点「订阅 Pro」等 | 支付宝扫码占位图 + 唯一应付金额（含几分钱尾差）+ 必须按显示金额付款的警示 + 2 秒轮询「正在确认付款」+ 关闭订单 / 我已完成付款 |
| 兑换会员码 | 会员卡 → 兑换会员码 | 先预览（套餐、时长、当前到期、新的到期）再确认；无效、过期、已用、超 365 天各有可操作提示 |
| 订单记录 | 会员卡底部链接 | 待支付可继续支付或关闭；已支付只展示，无「取消自动续费」入口（首版不自动扣款） |
| 额度用量 + 80% 提示 | 概览 | 账号按 `credentials` 行数口径；每日执行按北京时间业务日重置 |
| 通知记录 | 会员卡底部链接 | 所有赠送、到期、购买、兑换通知可追溯，可全部标为已读 |
| 到期回落 Free | 场景「已到期回落 Free」 | 保留 1 个任务、暂停其余 3 个，配置与凭据保留 30 天；保留项弹窗由「保留任务」打开 |
| 管理端会员运营 | 云端中心 → 管理 | 新增 3 个分区：会员管理（名单 + 发放批次）、订单与对账（待认领流水关联/忽略 + 订单退款登记）、兑换码与赠送（批量生成、原码只显示一次）；运营概览加商业概览 4 指标 |

## 设计稿里的演示场景

云端中心顶部那排虚线框按钮只在设计稿里有：

1. **老用户首发赠送**：Plus · 还有 31 天（上线老用户 1 个月 Plus）
2. **到期前 7 天内**：Plus · 还有 3 天，会员卡出现到期提示 + 「保留任务」「续费」
3. **已到期回落 Free**：Free，3 个云端任务被暂停并提示恢复入口
4. **新注册赠送**：Starter · 还有 30 天（新用户 1 个月 Starter）
5. **Free 免费用户**：未获赠，1 个任务

右侧主题按钮切深色；页脚「重置演示」回到第 1 个场景。

## 和真实实现的对应关系

- 价格与权益数据在 `data.ts`，与 `docs/云端付费会员制方案.md` §3 及 `cloud/src/membership.rs` 对齐；改价请两边一起改。
- 支付弹窗的「尾差」对应 `billing.rs::create_order` 给 `pay_cents` 加的 0–99 分唯一偏移。
- 套餐到期顺延用自然月月末截断（`addMonths`），与 `billing.rs::add_months` 一致。
- 兑换码的 365 天上限、订单 15 分钟有效（`ORDER_TTL_SECS`）、退款 7 天窗口、无自动续费，取自方案 §3.13/§5.2/§6.5。
- 演示数据全部是本地内存状态，不读写 localStorage，不连接后端。

## 构建与验收

```powershell
node design-prototype/membership-flow/build.mjs
npx tsc -p design-prototype/membership-flow/tsconfig.json
```

`build.mjs` 用 vite lib 模式把 `main.tsx` 打成单文件 `../membership.html`（内联 CSS 与 JS，带 CSP，`@tauri-apps/*` 走 `native.ts` 桩）。

已实测（1100 宽浅/深、760、720、390）：无横向溢出；套餐卡片 5 列 → 3 列 → 2 列；支付弹窗 640px 居中；`membership-card` / `membership-plan` / `membership-usage` 无内容裁切。交互流程（购买到账、兑换、到期保留、通知已读、管理端 3 个分区、场景切换）用 CDP 点击走通。

注意：设计稿里的二维码是**占位图案**，不是可扫的支付宝收款码；真实接入时由服务端配置收款码图片。
