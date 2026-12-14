# 签到预制站点扩充方案

> 本文保留早期调研时的数量和路径。当前两项浏览器模板、六项本机提醒与跨日验证规则见[签到扩展实施记录](签到自动化扩展开工规划.md)。

> 结论先行：**不要抄「站点数量」，抄「协议化」。**
> 现在缺的不是执行能力，而是协议覆盖面与站点条目的供给方式。
> 目标形态：新增一个同协议站点从「写 60 行 Rust 结构体」降到「填一行 JSON」，同协议站点无限复用。

---

## 1. 现状盘点（实测，非推测）

| 事实 | 位置 | 含义 |
| --- | --- | --- |
| 内置模板只有 1 条：`agentrouter.daily-login` | `src-tauri/src/checkin/template.rs:349-352` | 首屏站点列表是空的，用户不知道能用什么 |
| 识别器只认 New API 一族，其它一律报「不是支持的站点类型」 | `src-tauri/src/checkin/probe.rs:118`、`probe.rs:33` | 论坛、PT、独立站全部识别不出来 |
| 已有「粘贴网址 → 只读探测 → 生成模板 → 加进列表」完整链路 | `src/App.tsx:559-583`、`probe.rs:98` | **这条路已经通了，不用新建** |
| 已有 `custom:` 前缀的用户自定义站点体系 | `template.rs:27`、`template.rs:373-399` | 多实例站点只需要改 id 规则 |
| 已有 New API 协议常数（`/api/user/self`、`/api/oauth/:provider`、`quota_per_unit=500000`） | `probe.rs:33-60`、`template.rs:645-680` | 协议知识已在，只是没有抽成独立层 |
| 已有重试与 `Retry-After` 退避 | `scheduler.rs:373-405` | 缺的是「账号级冷却 / 连败熔断」 |
| `template.rs` 1247 行 | `wc -l` | 已超体量红线，加协议必须先拆文件 |

**结论：不是「能签到的站太少」，而是「能被识别并被声明出来的站太少」。**

一个直观反证：现在把任意一个 New API 站（AnyRouter、各种公益中转站）地址粘进去，大概率能直接签到；但把恩山论坛、NodeSeek、V2EX 的地址粘进去，只会得到一句「不是支持的站点类型」。用户感知到的「预制少」，实际是这个报错。

---

## 2. 外部调研：三条范式，只有一条适合我们

| 项目 | 规模 | 描述方式 | 对我们的适配度 |
| --- | --- | --- | --- |
| [qd-today/qd](https://github.com/qd-today/qd) + [templates](https://github.com/qd-today/templates) | 300+ 个 `.har`（PR 编号已到 #1243） | HAR 请求回放，Jinja 变量 + 正则断言 | ⚠️ 理念可抄（模板即数据、版本化分发），实现不可抄（HAR 内含明文 Cookie，与我们「凭据进 Windows 凭据管理器」的边界直接冲突） |
| [Sitoi/dailycheckin](https://github.com/Sitoi/dailycheckin) | 17 站 | 每站一个 Python 模块，README 标 🟢🔴🟡 + 检查日期 | ✅ 抄它的**状态标注法**；❌ 不抄「每站写代码」 |
| [smallfawn/QLScriptPublic](https://github.com/smallfawn/QLScriptPublic) | ~290 个脚本 | 逆向站点接口，目录即分类 | ❌ 纯脚本，无抽象，不可维护 |
| [emby-keeper](https://github.com/emby-keeper/emby-keeper) | 50+（含大量灰站） | Pyrogram + 签到器基类 | ❌ 是「保号」不是「签到」，场景不同 |
| [leolulu/newapi-daily-checkin](https://github.com/leolulu/newapi-daily-checkin) | 任意 New API 实例 | 适配器 + `sites.json`，只改配置不改源码 | ✅✅ **最接近我们的目标形态**，可完整借鉴 |
| [smart-open/TraeWorkAssistant](https://github.com/smart-open/TraeWorkAssistant) | 6 个 AI 应用 | Tauri 2 + Rust + SQLite + 加密保险库，MITM 抓凭据 | ✅ 抄它的**错误分类冷却状态机**；❌ 不抄 MITM 抓包 + 设备指纹重置（风控/封号风险） |
| [L0NE-6/WorkBuddy-Daily](https://github.com/L0NE-6/WorkBuddy-Daily) | 单生态 45 项任务 | 单文件 Python + 回读确认 + 补签队列 | ✅ 抄它的**分级补签队列**与「不以 HTTP 200 冒充成功」 |

### 一条关键证据：协议可通用化的边界在哪

QD 官方模板库里同时存在：

- `PT通用签到保号.har`
- `PT通用过CF签到保号.har`
- `SSPANEL机场通用签到.har`

**却没有任何一份「Discuz通用签到.har」或「论坛通用签到.har」。**

这条对比说明：**能通用化的边界是「同一份服务端源码」，不是「同一类产品」。**

- New API / One API：同一份源码 → 一个协议适配器覆盖全部站点，新增只是参数。
- NexusPHP（PT 站）：同一份源码 → 通用签到页（`attendance.php`）成立。
- SSPanel（机场）：同一份源码 → 通用签到成立。
- Discuz 论坛：论坛程序相同，但签到插件（`dsu_paulsign` / `k_misign` / 自研）五花八门 → **只能做通用启发式，做不到零配置**。

所以「协议族」必须分成强、弱两档，不能一概而论。任何声称「一个模板覆盖所有论坛」的方案都是错的。

---

## 3. 明确不抄的三件事

| 不抄 | 理由 |
| --- | --- |
| **HAR 请求回放** | HAR 文件里带明文 Cookie / token，拷进来就要落盘，与现有凭据边界（`mod.rs:6-10` 明确写了 config/ledger/run_log 只存引用）冲突；且 B站、贴吧、什么值得买这类主流站已全面上滑块/验证码，HAR 天然过不了 |
| **每站脚本硬编码** | 30 个站 = 1800 行不可共享的代码，站点一改版全体失效，维护成本线性增长。dailycheckin 的「检查日期」列就是这个模式的墓志铭 |
| **AI 应用设备指纹池与成长任务包（Trae/WorkBuddy/Qoder）** | 需要读取或伪造客户端身份、设备特征或批量成长事件，带来风控和账号风险。**本期不做**。WorkBuddy 每日签到单独按[扩展开工规划](签到自动化扩展开工规划.md)评估 |

---

## 4. 主方案：协议层 + 声明式条目 + 分层预制

### 4.1 把 `SiteTemplate` 拆成「能力」与「数据」

现在一个 `SiteTemplate`（`template.rs:39-77`）同时承载了两类信息，导致每个站必须复制一遍协议行为：

- **协议身份**（协议该怎么做）：`login_path`、`self_api`、`action`、`balance`、`logout_api`
- **站点数据**（这个站是谁）：`id`、`label`、`origin`、`hosts`、`alt_origins`

拆开后：

```
ProtocolProfile（协议，~8 个，写代码）
  ├─ newapi.v1        已具备
  ├─ oneapi-legacy    路径差异，兼容分支
  ├─ nexusphp         签到页 attendance.php / mybonus.php
  ├─ sspanel          /auth/login + /user/checkin
  ├─ discuz-generic   签到页发现 + 按钮/文本启发式
  ├─ discourse        每日访问 + session
  └─ generic-web      纯声明式：goto + click + assert（兜底）

SiteEntry（站点，写数据）
  ├─ protocol: "newapi.v1"
  ├─ origin: "https://xxx.example"
  └─ 版本、状态、验证日期、证据
```

**收益**：New API 一族从「每站 60 行」变成「每站 1 行」。这一档理论上无限，因为粘 URL 就能自动识别。

### 4.2 站点条目从 Rust 常量迁到内嵌 JSON

现在内置站点是 `OnceLock<Vec<SiteTemplate>>`（`template.rs:349-352`），加一个站要改代码、重编译、发版。

改为：

```jsonc
// assets/sites/newapi.json（随包内嵌，离线可用）
{
  "registry_version": "20261212",
  "protocol": "newapi.v1",
  "sites": [
    { "id": "agentrouter", "label": "AgentRouter",
      "origins": ["https://agentrouter.org", "https://ps.air-outer.com"],
      "status": "verified", "verified_at": "2026-12-11",
      "category": "ai-relay", "note": "GitHub / LinuxDO 登录" },
    { "id": "anyrouter", "label": "AnyRouter", "origins": ["..."],
      "status": "pending" }
  ]
}
```

强协议站点只写数据；弱协议站点额外带一小段步骤声明：

```jsonc
{ "id": "v2ex", "protocol": "generic-web",
  "steps": [
    { "goto": "/mission/daily" },
    { "click": "领取 X 铜币" },
    { "assert_text": ["已领取", "铜币"] }
  ],
  "status": "pending" }
```

### 4.3 通用执行器：把 `Action::Click` 升级为「步骤 + 断言」

现有 `Action`（`template.rs:79-105`）只有 `Relogin` 和 `Click` 两个硬编码流程。`Click` 的四要素（`page` / `button_text` / `action_api` / `receipt_field` + `status`）其实已经是一个极简步骤序列了 —— 只是不能表达「多步」和「页面文本断言」。

扩展方向（保持向后兼容，老字段继续有效）：

| 能力 | 现状 | 目标 |
| --- | --- | --- |
| 多步跳转 | 只能一步 `page` | `steps: [goto, goto, click]` |
| 成功判据 | 只能 `data[field] === true` | 加 `assert_text` / `assert_json_path` / `assert_dom` |
| 已签判据 | `already_messages` 关键字 | 同上，可配正则 |
| 前置条件 | 无 | `precondition_text`（如「请先登录」→ 直接判 NeedsAuth） |
| 限流识别 | 429 硬编码（`adapter.rs:37`） | 加 `rate_limit_patterns`（部分站回 200 + 中文提示） |

这一步是把「弱协议」纳入声明式的关键：Discuz 论坛族能靠「找到签到按钮 + 断言页面出现『签到成功』」跑起来，不必为每个论坛写代码。

### 4.4 三源合并的 registry

```
内置 sites/*.json（随包，永远可用）
   ↓ 被覆盖
远程清单（可选订阅，我们自己的 CDN / GitHub raw）
   ↓ 被覆盖
用户添加（custom:，本地配置，最高优先级）
```

合并规则：同 `id` 高优先级覆盖低优先级；`version` 更大才更新；远程拉取失败静默回退内置（24h 检查一次，借鉴 QD 的 `tpls_history.json` 机制）。

远程清单的价值不是「多」，而是**站点改版后不用发版就能修**。这是 QD 能维持 300+ 模板的唯一原因，也是我们必须有的配套。

### 4.5 健康度状态机（没有这个，预制越多体验越差）

站点条目带状态，每次执行结果回写：

| 状态 | 触发 | 用户可见 |
| --- | --- | --- |
| `verified` | 本机连续 2 个周期拿到回执 | 「已验证」 |
| `pending` | 有模板但未实测 | 「待验证」 |
| `stale` | 超过 30 天未成功 | 「可能已失效，建议重试」 |
| `broken` | 连续 3 次非网络类失败 | 自动暂停该任务 + 通知「站点已改版」 |

现在 `CheckinOutcome` 已有 9 种分类（`result.rs:13-51`），只差把结果按站点维度聚合。这是**低成本高收益**的一项：用户的信任来自「它告诉我为什么失败」，不是「它支持 300 个站」。

---

## 5. 预制清单：分三档投放，先做「参数化即得」的

### 第一档：强协议（新增站 = 一行配置，优先做）

| 协议 | 覆盖 | 新增成本 | 备注 |
| --- | --- | --- | --- |
| New API 一族 | AgentRouter、AnyRouter、任意公益/中转站 | 已有识别器，补内置条目 | **本档主力**。粘 URL 即用，等于无限预制 |
| One API（旧分支） | 老版本中转站 | 一个协议分支（`/api/user/auth/logout` 差异） | 探测时按 `/api/status` 字段判版本，自动选分支 |
| NexusPHP（PT） | 各类 PT 站 | 一个协议 + 每条 data | QD 的「PT通用签到」证明可通用；用户量窄，排第二优先 |
| SSPanel（机场） | 各类机场 | 一个协议 + 每条 data | QD 有「SSPANEL机场通用签到」；同上 |

### 第二档：弱协议（一条站点声明 + 通用启发式）

| 站点/族 | 预置方式 | 风险 |
| --- | --- | --- |
| Discuz 论坛族（恩山、hostloc、吾爱破解、chiphell、卡饭） | `discuz-generic` + 每站签到页路径 + 按钮文本 | 插件不统一，需逐站实测；部分站要「访问空间」而非点按钮 |
| V2EX | `generic-web`，`/mission/daily` 领铜币 | 单站，但典型，验证步骤引擎够不够用 |
| NodeSeek | `discourse` 或 `generic-web` | 有 CF 风控，需要真实浏览器（我们本来就是 CDP，OK） |
| 飞牛 NAS club | `generic-web` | dailycheckin 2025-12-09 刚更新，说明站点活着 |
| 其它 AI 中转/公益站 | 走第一档自动识别 | 不内置域名，靠用户粘 URL —— 规避清单维护与合规风险 |

### 第三档：明确不做（附理由，避免反复讨论）

| 不做 | 理由 |
| --- | --- |
| B站 / 贴吧 / 爱奇艺 / 什么值得买 / 阿里云盘 | 需 App 签名或强风控，单站维护成本高，与「桌面签到工具」用户群重叠度低 |
| 小米运动刷步 | 本应用已有 Zepp 刷步，同类需求已覆盖 |
| Emby 保活 | 是「保号 + 模拟播放」不是签到，另立项 |
| 设备指纹对抗及 AI 应用成长任务包 | 本期不做。WorkBuddy 每日签到按[扩展开工规划](签到自动化扩展开工规划.md)单独评估 |
| 微信小程序类 | 需要抓小程序包 + 微信登录态，边界太深 |

---

## 6. 比站点更值得抄的四个机制

这四条在调研项目里都被反复验证过，且**与站点数量无关，投一次收全部站点的益**：

1. **错误分类冷却**（TraeWorkAssistant）
   区分 `fail_kind`：网络类 → 退避重试；风控/限流 → 冷却到窗口结束；凭据失效 → 暂停 + 直达重新授权。我们现在 `scheduler.rs:373` 只有统一指数退避，站点被限流时会一直重试到次数耗尽，反而加重风控。

2. **分级补签队列**（WorkBuddy-Daily）
   只有站点明确返回「稍后重试」才入队，首次失败后第 10 / 40 分钟各补一次，每次先查状态再补。对应到我们：`Retryable` 与 `NeedsVerification` 走不同队列，且补签前必查 `StatusQuery`，不重复提交。

3. **随机执行窗口**
   固定 08:30 签到是最容易被识别的指纹。调度时在窗口内取随机偏移（如 08:30 ± 25 分钟），同一站点的多账号错峰。改动量极小，收益明确。

4. **模板状态标注 + 检查日期**（dailycheckin 的 🟢🔴🔵🟡🟤）
   用户能一眼看出「这个模板上次验证是什么时候」。对应到 §4.5 的 `verified_at` 字段，UI 上直接显示，比任何宣传都有说服力。

---

## 7. 落地节奏

| 阶段 | 交付 | 验收 |
| --- | --- | --- |
| **P0**（1 周） | 拆 `ProtocolProfile` / `SiteEntry`；`template.rs` 拆成 `protocol/` + `registry.rs`（单文件 ≤400 行）；内置条目迁 JSON；补 AnyRouter 等 3-5 条 New API 站；健康度状态回写 | 粘 5 个不同 New API 站全部识别成功；老 AgentRouter 任务不回归；`cargo test` + `tsc` 全绿 |
| **P1**（2 周） | `generic-web` 步骤引擎（goto/click/assert）；Discuz 通用 + V2EX + NodeSeek 各一条；状态机 UI（已验证/待验证/已失效） | 每条新模板在真实账号跑通 2 个周期；连续 3 次失败能自动暂停并通知；mock 站点覆盖「按钮消失」「文案改版」 |
| **P2**（按需） | 远程清单订阅（24h 检查 + 版本合并 + 失败回退）；PT / SSPanel 协议；随机窗口 + 分级补签队列 | 远程清单改一条站点数据，客户端不用发版即生效；断网时回退内置仍可跑 |

**每阶段都只加协议，不加单站定制。** 这是控制维护成本的唯一办法。

---

## 8. 主要风险

- **「同协议」不等于「同行为」**。New API 各分支版本有差异（签到接口开关、`/api/user/auth/logout` 路径），必须探测后选分支，不能假设。
- **弱协议命中率不确定**。Discuz 论坛族的签到插件差异大，预置成功率可能只有 60-70%，必须靠 §4.5 的状态机诚实告知，而不是假装成功。
- **预置域名清单的合规与声誉**。建议只内置「有明确运营方的公开服务」；小众/灰色站一律让用户粘 URL 走自动识别，不进内置清单。
- **文件体积失控**。`template.rs` 已 1247 行，再加协议必然变成巨无霸。P0 必须先拆再改。
- **预制越多，失败越多**。这是必然的。状态机 + 诚实的失败分类是「预制扩充」能否被用户接受的前提，不是可选项。

---

## 9. 需要你拍板的三件事

1. **第一档优先做哪个**：New API 补齐（最快见效，用户群最对口）还是 NexusPHP/SSPanel（协议证明力更强，但用户量窄）。我建议前者。
2. **远程清单谁来托管**：自己 CDN / GitHub raw / 暂不做（先只发内置）。我建议先不做订阅，P2 再上，避免一开始就背运维。
3. **合规红线**：内置清单是否只放公开可查的 AI 服务站点，其余全部走「粘 URL 识别」。我建议是。

---

## 实施状态（2026-12-12，P0）

代码在 `feat/site-checkin` 工作区，**尚未提交**。

### 已落地

| 交付 | 位置 | 说明 |
| --- | --- | --- |
| 模板模块拆分 | `src-tauri/src/checkin/template/{mod,validate,provider}.rs`（257 / 322 / 69 行） | 原 `template.rs` 1247 行拆完，生产文件全部 ≤400 行，对外 API 不变 |
| 站点注册表 | `src-tauri/src/checkin/registry.rs`（353 行） | 内置 JSON + 用户配置两源合并；远程订阅留了同样的入口 |
| 站点条目数据 | `src-tauri/assets/sites/newapi.json` | 加站只改这份 JSON，不再改 Rust、不再发版 |
| 内置站点 | AgentRouter（迁移）+ AnyRouter（新增） | 两条都标 `pending`：没有本机实测记录就不能写 `verified` |
| 协议层雏形 | `registry.rs` 的 `protocol()` | `newapi.v1` 一处定义登录页 / 账号接口 / 注销 / 余额字段，站点只声明「我是谁」 |
| 健康度回写 | `src-tauri/src/checkin/health.rs`（含 8 条单测） | 从账本反推：30 天内有成功→已验证；3 条连续硬失败→已失效；网络类失败不参与判定 |
| 不支持类型识别 | `src-tauri/src/checkin/unsupported.rs` | 京东、淘宝、拼多多、美团、抖音、小红书、微博、B 站、网盘等 15 个域名族，命中即给出「签到在 App 里」的结论，且不发网络请求 |
| 界面提示 | `src/App.tsx` 的 `statusHint()` | 待验证 / 可能已失效 / 已失效各有对应说明；已验证不额外打扰 |
| 探测走系统代理 | `src-tauri/src/checkin/net.rs`（含 4 条单测） | 签到执行走 WebView2 的 `fetch`，本来就跟随系统代理；探测走 reqwest，**只读环境变量、不读 Internet Settings**。于是「浏览器能打开、粘进探测框却报连不上」。改法是兜底不是覆盖：先按原方式发，真连不上才读注册表里的系统代理重试 |
| 401 假阳性修正 | `probe.rs` 的 `classify_checkin()` | New API 的登录守卫对**所有** `/api/user/*` 都回 401，连 `/api/user/self` 也一样。原逻辑把 401 当成「有独立签到接口」，实测 AgentRouter 就被误判成 `Independent`，会生成一个点不到按钮的模板。现在先用账号接口做对照，全站都要登录时只信 `checkin_enabled`，字段也没有就按登录触发 |

### 关键设计取舍

**没有改 `SiteTemplate` 的字段。** 它是配置序列化契约（`config.site_templates` 直接存它），前端也有同名 TS 接口。加协议层时如果动它，`adapter` / `bind` / `execute` / `e2e` / 旧配置全要跟着改。所以选了「保留运行时结构，新增输入格式」：JSON 条目在 `registry::expand()` 里展开成现有 `SiteTemplate`，下游零改动，旧配置照常读。

健康度同理走 `SiteTemplateView`（`#[serde(flatten)]`），不落进配置。

### 主动延期（不是遗漏）

| 项 | 原计划 | 为什么往后放 |
| --- | --- | --- |
| 失效自动暂停任务 + 通知 | P1 | P0 只做「状态显示」。自动暂停会改任务状态机，要跟 `scheduler` 的暂停原因合并，属于独立改动 |
| 远程清单订阅 | P2 | 先只发内置，避免一上来就背 CDN 运维 |
| Discuz / V2EX / NodeSeek 条目 | P1 | 需要 `generic-web` 步骤引擎（goto/click/assert_text），只写 JSON 表达不了 |
| PT / SSPanel 协议 | P2 | 第二个协议族，等 `newapi.v1` 的展开逻辑被真实使用验证过再加 |

### 本机实测记录（2026-12-12）

先说清一件事：之前「本机连不上这两个站」是**探测方式**的问题，不是站点的问题。本机开着系统代理（`127.0.0.1:7897`），浏览器走代理所以正常；reqwest 直连被 reset，才误判成站点不可达。修掉代理回退后复测：

| 站点 | 实测结果 |
| --- | --- |
| `agentrouter.org` | `/api/status` 200，`system_name=Agent Router`，`quota_per_unit=500000`，形状与 new-api 一致；备用域 `ps.air-outer.com` 同源同内容。`/api/user/checkin` 与 `/api/user/self` 均 401「未登录且未提供 access token」——全站守卫，不能作为「有独立签到接口」的证据 |
| `anyrouter.top` | 域名存活，但 `/api/status` 返回的是 JS 反爬挑战页（`Content-Type: text/html`，混淆脚本），不是 JSON。所以它**无法靠粘地址识别**，只能从内置列表直接选；签到执行走内嵌浏览器，能跑 JS 过挑战，条目本身可用 |

两个站的**签到链路仍然没有验证**：签到要登录态，拿不到就只能推测。所以内置状态还是 `pending`，只是现在注释里写清了「已验证什么、没验证什么」，不是凭空预置。

另外补了一条指路：识别失败时如果这个 host 在内置清单里，不再只说「认不出」，而是直接告诉用户「这是内置的 AnyRouter，去列表里选」。这类被反爬挡住的站，用户凭自己无论如何也识别不出来，硬让他重试是没有意义的。

跑通一次后把 JSON 里的 `status` 改成 `verified`、补 `verified_at`，就能进入 `verified` 分支；之后账本会自己维护状态。

