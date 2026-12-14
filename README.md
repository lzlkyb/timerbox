# TimerBox

TimerBox 是一款本机优先的个人自动化工具（Windows / macOS），支持 Zepp Life 步数写入、站点签到和本机签到提醒，并可为符合条件的任务配置云端执行。

[![release](https://img.shields.io/github/v/release/lzlkyb/timerbox?style=flat-square)](https://github.com/lzlkyb/timerbox/releases)
[![build](https://github.com/lzlkyb/timerbox/actions/workflows/build.yml/badge.svg?branch=master)](https://github.com/lzlkyb/timerbox/actions/workflows/build.yml)
![platform](https://img.shields.io/badge/platform-Windows%2010%2F11%20x64%20%C2%B7%20macOS%2010.15%2B-c98a2e?style=flat-square)
![stack](https://img.shields.io/badge/Tauri%202-Rust%20%2B%20React%20%2B%20TS-6b4a24?style=flat-square)

日常调度默认由本机执行。启用云端执行后，指定任务及其所需凭据会同步到已配置的 TimerBox 云端服务。各任务的执行位置、支持条件和实测状态见下方说明。

![浅色主题](docs/screenshots/light.png)

<details>
<summary>深色主题</summary>

![深色主题](docs/screenshots/dark.png)

</details>

---

## 当前功能与验收状态

| 功能 | 当前状态 | 执行位置与限制 |
|---|---|---|
| Zepp Life 步数写入 | Windows 本机已完成真机全链路验证 | 支持多个启用账号。本机执行需要 TimerBox 进程运行且网络可用 |
| 后台自动签到 | WorkBuddy 和星驰 API 支持多账号，已通过模拟测试，真实账号待验收 | 每个账号单独创建任务，可选本机或云端。需要本人获准用于签到的有效访问令牌 |
| 浏览器签到任务 | 本机签到流程和站点模板已实现，内置模板及用户添加站点的真实签到仍待验证 | 使用独立浏览器和站点授权。本机执行需要 TimerBox 进程运行且网络可用 |
| 人工签到提醒 | 可创建六种预置提醒，支持测试通知和手动确认 | 仅限本机。需要 TimerBox 运行并允许系统通知。提醒和确认不计入站点成功次数 |
| 定时调度、补跑、重试和执行日志 | 已实现 | 本机错过的计划只会在 TimerBox 进程重新启动后按补跑规则处理，不保证设备关机或休眠期间准时执行 |
| 云端执行 | 桌面端与云端服务链路已实现，自动化验证使用 mock 上游 | 需连接已部署的 TimerBox 云端服务。符合条件的任务可在电脑关闭时由云端执行。真实站点和 Zepp 接口尚未在云端验收 |
| AI 对话建任务与故障分析 | 当前版本尚未实现 | 见 [产品路线图](docs/产品路线图.md) |

### 站点签到支持范围

| 站点或类型 | 本机状态 | 云端状态 |
|---|---|---|
| [WorkBuddy](https://www.workbuddy.cn/) | 已实现后台定时签到，真实回执待验证 | 已实现独立调度，未实测关机后领取 |
| [星驰 API](https://xingchiapi.com/) | 已实现后台定时领取，真实额度待验证 | 已实现独立调度，未实测关机后领取 |
| SeekAI | 本机试用。按 New API 格式检查账号和今日状态，兼容性与真实领取待验证 | 暂不开放 |
| 简直了 | 本机试用。定时只查状态，人工签到后回读，真实站点待验证 | 不支持自动处理图片验证 |
| AgentRouter | 内置模板，支持 GitHub 或 Linux DO 登录流程，真实账号跨日续登和签到回执待验证 | 不支持。该模板依赖浏览器中的退出后重新登录流程 |
| AnyRouter | 内置模板，协议细节和真实签到仍待验证 | 不支持。当前模板依赖浏览器登录流程 |
| 其他 New API / One API 站点 | 可探测和添加兼容站点，须逐站授权并验证 | 仅支持具备独立签到接口和状态查询能力的站点。每个站点仍须单独验证 |

### WorkBuddy 和星驰 API 后台自动签到

1. 打开「任务计划 → 新建任务 → 后台自动签到」，选站点，为每个账号分别填写昵称和访问令牌，也可选中已有提醒升级。绑定时只查询当日状态，确认可领取或已领取后才保存。尚未确认两站提供官方第三方签到授权入口。没有合规授权时可使用下方人工提醒。
2. 新账号默认每天 09:00 本机执行。每个账号可独立调整时间、暂停、查看记录和选择执行位置。本机按设备时间调度，云端按北京时间调度，签到日期按北京时间计算。
3. 令牌保存在系统凭据库。要在电脑关机时执行，先配对支持这两站的新版 HTTPS 云端服务，逐个任务切换至云端并确认同步成功。只有切换时才上传该任务的令牌。令牌过期后需切回本机，选中原任务更新授权，再重新启用云端。

每次先查询，明确可领时才提交，回读确认后才记录成功。两端各自按任务记录提交情况。结果待核实时先到站点确认，避免换端或重复建任务。不同令牌可能属于同一账号，程序无法自动识别这种重复。

### 浏览器签到如何启用定时

从「任务计划 → 新建任务 → 站点签到」选择站点。每个账号单独绑定。已有 SeekAI 或简直了提醒时，可在「新建任务 → 人工签到提醒」选原站点，点「绑定账号并升级原提醒」，保留原时间和暂停状态。仅在确认官方入口、站点允许对应操作后使用。试用模板无法确认账号或今日状态时不绑定。

- **SeekAI** 本次官网访问超时，试用模板仅在兼容 New API 状态字段和英文签到按钮时有效。需在两个不同日期单独点「执行」并获得提交后回读成功的证据，期间重启 TimerBox，才会定时执行。「已签到」不计入这两次验证。
- **简直了** 绑定后可按计划只读核对。未签时会提醒，在任务卡点「去签到并核对」，在打开的浏览器内自行完成签到和验证。软件最多等待约 3 分钟核对结果，不自动点击签到或处理验证码。

其他本机浏览器签到任务保留启用开关和时间。没有验收记录的授权只允许在任务卡单独点「执行」，暂不定时、补跑、批量执行或新开云端执行。登录触发型站点的首次绑定若收到明确签到回执，可计为第一天。完全退出并重启 TimerBox 后，在另一天单独执行并再次取得「签到成功」或「已签到」证据，任务卡显示「本机已验证」后按计划执行。更换账号、授权连接、入口、登录方式或模板后需要重新验证。升级前已交给云端的任务保留原执行位置。

独立签到站点可以在任务设置中点「只查今日状态」，不提交签到，也不累计验收进度。状态不明时不提交，提交后未能核实则记录「待核实」，请到站点核对。站点改版、登录限制和人工验证都可能影响运行。模板健康度与当前账号的验证进度分别记录。

### 人工签到提醒

在「任务计划 → 新建任务 → 人工签到提醒」选择目标并创建。默认每天本机时间 09:00 提醒，可修改时间和星期。点「去签到」才会打开对应入口，完成后回到任务卡点「我已完成今日签到」。确认只保存在本机，当天不再通知，次日恢复。点击入口、手动确认均不代表站点已发放额度。

| 目标 | 当前支持范围 |
|---|---|
| [WorkBuddy](https://www.workbuddy.cn/) | 尝试打开本机已安装的客户端，用户自行签到。需要自动执行时可升级为后台签到 |
| [星驰 API](https://xingchiapi.com/) | 打开网站，用户自行领取并核对。需要自动执行时可升级为后台签到 |
| [肖恩 AI（Toter）](https://go.toter.me/) | 打开网站，用户自行核对控制台记录。访问是否自动发放额度待验证 |
| [简直了](https://jianzhile.vip/) | 打开网站，可能出现的图片验证由用户完成 |
| SeekAI、WONG | 此处仅提醒。SeekAI 另有本机试用模板。WONG 原域名连接异常，须先核实入口 |

六项提醒不需要向 TimerBox 提供站点凭据，不同步到云端。站点准入证据与未完成的联调见[签到自动化扩展开工规划](docs/签到自动化扩展开工规划.md)。

### 本机与云端的执行边界

- **本机执行**由桌面端调度。关闭主窗口后，托盘进程继续运行。电脑关机、TimerBox 完全退出或网络不可用时，任务不能按原计划执行。应用下次启动时会按补跑规则处理当天最近的错过时间点。
- **云端执行**需要桌面端已配对到可用的 TimerBox 云端服务，并在具体任务上启用。电脑可以关闭，但云端服务必须运行且能访问目标站点。云端执行所需的任务信息和凭据会上传并加密保存。
- **站点签到上云有限制。** 只有可由独立接口执行且可查询签到状态的模板才适合云端。AgentRouter 和 AnyRouter 当前使用浏览器登录流程，因此只能本机执行。
- **云端真实站点尚未验收。** 云端仓库目前只完成 mock 上游自动化测试，New API 站点和 Zepp Life 的真实云端调用都没有实测。部署说明和边界见 [云端 README](cloud/README.md)。
- **当前没有 AI 功能。** 本版本没有自然语言建任务或 AI 故障诊断。

## 其他功能

| 功能 | 说明 |
|---|---|
| **多账号** | 逐账号执行，账号之间留可配间隔（默认 15s），降低触发 429 的概率 |
| **灵活时间表** | 每条任务可配多个时间点、星期白名单、随机延迟（只往后抖，不会提前） |
| **刷步失败重试** | 一轮里所有 Zepp 账号都失败才重试，最多 2 次；有账号成功则不重试 |
| **写入回读** | 提交后回读 Zepp Life 当日 `stp.ttl`，对不上就判失败，不靠「接口返回 200」当成功 |
| **Token 缓存** | 复用已有 `app_token`，避免每次完整登录；缓存失效才重新登录 |
| **本地加密存储** | 桌面账号密码与 token 使用 AES-128-CBC 加随机 IV 加密；密钥随应用分发，因此属于避免明文落盘的本地保护，不是强安全边界 |
| **原子写入** | 配置通过临时文件、`fsync` 和 `rename` 更新，降低中断写入留下半份配置的风险 |
| **只报失败** | 只有存在失败账号时才弹系统通知，成功静默 |
| **托盘常驻** | 悬停托盘看下次执行时间与上次结果；关掉窗口会释放 WebView 内存，后台调度继续跑 |
| **开机自启** | 默认开启，应用启动时按配置维护自启项 |
| **主题与自动更新** | 自动 / 浅色 / 深色主题；更新包支持多源竞速、断点续传和 minisign 验签 |

## 下载安装

从 [Releases](https://github.com/lzlkyb/timerbox/releases/latest) 下载对应平台的安装包。

**Windows**：`TimerBox_<版本>_x64-setup.exe`
- Windows 10 / 11 x64。Windows 11 自带 WebView2；Windows 10 若提示缺失，装一次 [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) 即可
- 安装包未做代码签名，首次运行会被 SmartScreen 拦一次：点「更多信息」→「仍要运行」

**macOS**：`TimerBox_<版本>_universal.app.tar.gz`（Apple Silicon 与 Intel 同一份，解压得 `TimerBox.app`）
- macOS 10.15 及以上。把 `TimerBox.app` 拖进「应用程序」即可
- **包是 ad-hoc 签名，未做 Apple 公证**，所以首次打开会被 Gatekeeper 拦一次。这是刻意的取舍（省下每年 US$99 的 Apple Developer 费用），不是包坏了：

  **方式一（推荐，一次性）** — 打开「终端」执行：
  ```bash
  xattr -dr com.apple.quarantine /Applications/TimerBox.app
  ```
  之后双击就能开。

  **方式二** — 双击 → 被拦 → **系统设置 → 隐私与安全性** → 下拉找到 TimerBox 的提示 → 点「仍要打开」。

  > ⚠️ **macOS 15 (Sequoia) 起，老办法「右键 → 打开」已经失效**，必须走上面两条之一。

  > 如果你用 `spctl -a -vvv` 查过看到 `rejected`，**不用在意**：它判的是「能否过公证策略」，ad-hoc 包永远过不了；而 Gatekeeper 实际只拦带隔离属性的包。清掉隔离属性后即可正常运行（这一点在 cc-bridge 的 CI 里用「带/不带隔离属性各启动一次」实测过）。

- **自动更新不受影响**：更新器直接解压替换 `.app`，不经浏览器那条路，新包不会带隔离属性。所以只有**首次安装**需要放行一次，之后全程无感
- 建议装在 `~/Applications/`（用户级）。装到 `/Applications/` 也能用，但每次更新会弹管理员密码框
- 发布细节见 [docs/mac-release.md](docs/mac-release.md)

国内网络可从 [Gitee 镜像](https://gitee.com/lzul/timerbox/releases) 下载，更新包同一份。

## 上手三步

1. **添加账号或站点授权** — Zepp Life 账号在「账号」页添加；浏览器签到在专用浏览器中授权，后台自动签到在新建任务时单独授权
2. **配置任务** — 选择任务类型、执行时间、星期和所需账号。任务卡会显示授权状态及本机或云端执行位置
3. **先运行并核对结果** — 用「执行」单跑一次，结果查看「执行日志」。站点任务按卡片提示完成跨日和重启验证后进入调度

> 账号需要在 Zepp Life 里绑定微信或支付宝，否则提交会成功但步数不会同步到运动页。App 里也提示了这一点。

## 工作原理

### 刷步链路

```
登录（或复用缓存 token）→ 查绑定设备 → 计算步数 → POST 步数模板 → 回读当日步数校验
```

提交走的是抓包得到的 `data_json` 模板，运行时替换日期、步数、设备 ID 三个锚点。网络抖动、超时、5xx、429 会退避重试 3 次（2s / 4s）。

步数不是固定值：按当前时刻放缩，`rate = clamp(当天已过分钟 / 1320, 0.6, 1.0)`，22 点之后取满值。所以在早上 8:30 跑出来的是区间下沿附近，晚上 22:49 跑才是完整区间 —— 这样看起来像一天里正常涨上去的。

### 调度

- 每个任务一条独立的执行轨道，各自算下一执行点；改时间表会即时重算，不需要重启
- 「今天跑没跑过」记在 `marker` 里，按任务 id 分开记，不同任务互不影响
- 调度线程有独立的监管者：线程 panic 后会被重启（带退避），不会静默死掉

## 数据存在哪

```
%LOCALAPPDATA%\com.timerbox.app\
├─ config.dat          配置 + 账号密码（AES-128-CBC，随机 IV，base64）
├─ tokens.dat          token 缓存（同上加密）
├─ timerbox.log        分级日志，按大小轮转
├─ sched_marker.json   每个任务当天是否已跑（明文，不含凭据）
└─ run_log.json        最近 200 条执行记录（明文，不含密码与 token）
```

加密定位是「不明文落盘」的本地自用保护，**不是强安全边界** —— 密钥随二进制分发。要更强保护（DPAPI / 用户密钥）换掉加解密两个函数即可，上层不用改。

界面右上角「日志」按钮会用记事本打开 `timerbox.log`，反馈问题时直接附上。

## 自动更新

- 清单：GitHub Release 的 `updater.json`，以及 Gitee 镜像 `releases` 分支上的 `latest/updater-gitee.json`
- 下载：从清单派生 GitHub / gh-proxy / Gitee 三条地址，并发测速后择优，支持断点续传与跨重启续传
- 校验：minisign 验签 + 版本绑定校验（签名里的版本必须等于清单声明的版本，防止拿旧包顶替）
- 强制更新策略单独一份文件（`update-policy.json`），判定原则是 fail-open：网络失败、字段非法、签名不对一律不强制，避免一次 CDN 抖动让所有人打不开软件

### 版本历史

摘要取自各版 `CHANGELOG.md` 的「更新摘要」，由 `npm run release` 自动插行，不用手改。
详细条目在[更新日志](CHANGELOG.md)，软件里的「设置 → 关于 → 更新历史」也能离线翻。

| 版本 | 日期 | 摘要 |
| --- | --- | --- |
| v0.2.4 | 2026-12-14 | 不开浏览器也能签到；云端按每个时间点各跑一次；mac 上点执行不再卡住整个窗口。 |
| v0.2.3 | 2026-12-14 | 任务可以交给云端代跑，电脑关着也能按时执行；站点签到也能直接建任务了。macOS 版也有了。 |
| v0.2.2 | 2026-12-11 | 应用图标换成暖棕描边，跟界面里的琥珀色统一成一套。 |

## 从源码构建

前置：Node.js 22+、Rust stable；Windows 需要 MSVC 工具链与 WebView2 Runtime。

```bash
npm install
npm run tauri dev      # 开发模式，热更新前端
npm run tauri build    # 出 NSIS 安装包（需签名私钥才能产出 .sig）
```

macOS 打 universal 包（Apple Silicon + Intel 合一）：

```bash
rustup target add aarch64-apple-darwin x86_64-apple-darwin
npx tauri build --target universal-apple-darwin --bundles app
```

签名路线（ad-hoc，不需要 Apple 账号）与首次安装的放行方式见 [docs/mac-release.md](docs/mac-release.md)。

`npm run build` 会先跑 `scripts/sync-version.mjs`，把 `package.json`、`Cargo.toml`、`tauri.conf.json` 三处版本号对齐 —— 版本号只有一个真源。

### 本地门禁

```bash
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test
npx tsc --noEmit
npm test
node scripts/sync-version.mjs --check
```

六项全绿才提交。CI（`.github/workflows/build.yml`）跑同一套，并显式打开下面这项浏览器端到端；`v*` tag 触发构建并发布到 GitHub Release，再镜像到 Gitee。

站点签到的端到端测试要启动本机的 Edge / Chrome（无头运行，不需要桌面会话）。本机的常规 `cargo test` 不跑它，显式开启才跑；每个用例各起一个本机模拟站点，不访问公网：

```bash
TIMERBOX_BROWSER_TESTS=1 cargo test --manifest-path src-tauri/Cargo.toml checkin::e2e -- --test-threads=1
```

再加 `TIMERBOX_REAL_SITE=1` 会多跑一项真实站点的**只读**预检：只打开 AgentRouter 登录页核对入口，不点按钮、不登录。

## 项目结构

```
src/                        React 前端
├─ App.tsx                  页面骨架：顶栏 / 任务 / 账号 / 日志
├─ TaskCard.tsx             任务卡（时间点、星期、抖动、步数区间、站点授权）
├─ TimePicker.tsx           时间选择控件
├─ UpdatePanel.tsx          更新面板（版本、进度、切源提示）
├─ checkin.ts               签到结论、授权状态与可执行性的判定
├─ theme.ts                 三档主题 + 跟随系统
├─ tokens.css               设计 token（浅/深两套值）
└─ api.ts                   invoke 封装

src-tauri/src/              Rust 后端
├─ scheduler.rs             时间表 → 下一执行点、补跑、失败重试
├─ supervisor.rs            后台线程 panic 自愈
├─ runner.rs                单任务执行编排（多账号、间隔、汇总）
├─ zepp/                    登录 / 设备 / AES 参数 / 提交 / 回读
├─ checkin/                 站点签到：模板 / 结果 / 提交登记 / 浏览器执行器 / 适配器 / 账号绑定
├─ config.rs                配置结构与校验（含旧版本迁移）
├─ store.rs                 加密落盘
├─ atomic.rs                原子文件写入
├─ run_log.rs               执行记录
├─ notify.rs                失败通知
├─ window.rs                窗口生命周期与几何记忆
├─ window_guard/            mac 窗口几何自愈（Resize / Focus 分流，纯函数可单测）
├─ mac_window.rs            mac 全屏状态机（异步 Space 切换、延迟 hide、看门狗）
└─ update/                  检查 / 竞速下载 / 续传缓存 / 验签 / 强制更新策略
```

## 已知限制

- **Windows 已跑通全链路真机验证**。macOS 的窗口层已进 CI（`macos-latest` 门禁 + universal 构建），但真机安装、拖拽手感与自动更新还差一次人工验收
- 站点签到目前内置 AgentRouter 和 AnyRouter 模板，并可添加兼容的 New API / One API 站点。内置模板状态为「待验证」，用户添加的站点也需要逐站验收。AgentRouter 的跨日续登、签到日切及不同登录提供方的实际表现仍待真实账号验证
- 云端执行目前只通过 mock 上游自动化测试，尚未用真实 WorkBuddy、星驰 API、New API 站点或 Zepp Life 账号验收。AgentRouter 和 AnyRouter 的浏览器登录模板不能由云端执行；云端刷步只支持单个启用的 Zepp 账号
- 依赖 Zepp 的非公开接口，官方改动可能导致某天突然失效。失效时日志里会有明确的 HTTP 状态与返回体
- Windows 安装包没有代码签名证书，每次新版本首次运行都会被 SmartScreen 提示；macOS 包是 ad-hoc 签名（未公证），首次打开需要手动放行一次，详见[下载安装](#下载安装)

## 免责声明

本项目仅供个人学习与技术研究使用，与 Zepp / 华米科技无任何关联，使用的是非官方公开接口。使用本工具写入的数据可能违反服务条款，由此产生的账号风险由使用者自行承担。请勿用于商业用途或大规模分发。

## 许可证

本仓库暂未声明开源许可证。在补充许可证之前，默认保留所有权利 —— 如需引用或分发，请先开 issue 联系。
