# TimerBox

桌面端本地定时任务工具（Windows / macOS）。目前只做一件事：**按你设定的时间点，把当日步数写进 Zepp Life。**

[![release](https://img.shields.io/github/v/release/lzlkyb/timerbox?style=flat-square)](https://github.com/lzlkyb/timerbox/releases)
[![build](https://github.com/lzlkyb/timerbox/actions/workflows/build.yml/badge.svg?branch=master)](https://github.com/lzlkyb/timerbox/actions/workflows/build.yml)
![platform](https://img.shields.io/badge/platform-Windows%2010%2F11%20x64%20%C2%B7%20macOS%2010.15%2B-4a6cf7?style=flat-square)
![stack](https://img.shields.io/badge/Tauri%202-Rust%20%2B%20React%20%2B%20TS-24c8db?style=flat-square)

它不是云服务，没有账号体系，不联网上报任何东西。跑在你自己的机器上，数据只落在本地磁盘。

![浅色主题](docs/screenshots/light.png)

<details>
<summary>深色主题</summary>

![深色主题](docs/screenshots/dark.png)

</details>

---

## 特性

| | |
|---|---|
| **多账号** | 逐账号执行，账号之间留可配间隔（默认 15s），降低触发 429 的概率 |
| **灵活时间表** | 每条任务可配多个时间点、星期白名单、随机延迟（只往后抖，不会提前） |
| **补跑** | 关机、休眠或崩溃错过执行点，下次启动会补跑当天最近那个已过的时间点 |
| **失败重试** | 一轮里所有账号都失败才重试，间隔 30 分钟递增，最多 2 次；有账号成功则不重试 |
| **写入回读** | 提交后回读云端当日 `stp.ttl`，对不上就判失败，不靠「接口返回 200」当成功 |
| **Token 缓存** | 复用已有 `app_token`，避免每次完整登录；缓存失效才重新登录 |
| **加密落盘** | 账号密码与 token 用 AES-128-CBC + 随机 IV 加密；写入走「临时文件 + fsync + rename」，断电不会留下半截配置 |
| **只报失败** | 只有存在失败账号时才弹系统通知，成功静默 |
| **托盘常驻** | 悬停托盘看下次执行时间与上次结果；关掉窗口会释放 WebView 内存，后台调度继续跑 |
| **开机自启** | 默认开启，每次启动按配置自愈注册表项（exe 路径变化也能纠正） |
| **双主题** | 自动跟随系统 / 浅色 / 深色，选择存本地 |
| **自动更新** | 三源竞速 + 断点续传 + minisign 验签，装完自动重启 |

## 下载安装

从 [Releases](https://github.com/lzlkyb/timerbox/releases/latest) 下载对应平台的安装包。

**Windows**：`TimerBox_<版本>_x64-setup.exe`
- Windows 10 / 11 x64。Windows 11 自带 WebView2；Windows 10 若提示缺失，装一次 [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) 即可
- 安装包未做代码签名，首次运行会被 SmartScreen 拦一次：点「更多信息」→「仍要运行」

**macOS**：`TimerBox_<版本>_universal.dmg`（Apple Silicon 与 Intel 同一份）
- macOS 10.15 及以上。拖进「应用程序」即可
- 已签名并公证，首次打开是正常的「从互联网下载」确认，不是「已损坏」
- 发布细节与凭据配置见 [docs/mac-release.md](docs/mac-release.md)

国内网络可从 [Gitee 镜像](https://gitee.com/lzul/timerbox/releases) 下载，更新包同一份；DMG 只在 GitHub 提供。

## 上手三步

1. **加账号** — 右侧「账号 › 添加」，填 Zepp Life 的邮箱或手机号 + 密码。保存后密码只显示为「已保存」，不回显
2. **配任务** — 任务卡里点「展开」，设置时间点、星期、随机抖动、步数区间；时间用选择器点，不用手输
3. **等它跑** — 也可以随时点「执行」单跑一次。结果看「执行日志」，失败会弹通知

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
- 「今天跑没跑过」记在 `marker` 里，按任务 id 分开记，所以刷步和未来的签到互不影响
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
npx tauri build --target universal-apple-darwin --bundles app,dmg
```

mac 的产物必须签名并公证才能给别人用，配置见 [docs/mac-release.md](docs/mac-release.md)。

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

- **Windows 已跑通全链路真机验证**。macOS 的窗口层、签名与公证已经进 CI（`macos-latest` 门禁 + universal 构建），但真机安装、拖拽手感与自动更新还差一次人工验收
- 任务类型有「刷步」和「站点签到」。签到目前只接了 AgentRouter（登录即签到），**还没有用真实账号完成验收**：跨日续登、站点日切、GitHub / Linux DO 是否会要求人工确认都待实测；站点改版后需要更新模板并升版本号
- 依赖 Zepp 的非公开接口，官方改动可能导致某天突然失效。失效时日志里会有明确的 HTTP 状态与返回体
- Windows 安装包没有代码签名证书，每次新版本首次运行都会被 SmartScreen 提示；macOS 的包已签名并公证，不受此影响

## 免责声明

本项目仅供个人学习与技术研究使用，与 Zepp / 华米科技无任何关联，使用的是非官方公开接口。使用本工具写入的数据可能违反服务条款，由此产生的账号风险由使用者自行承担。请勿用于商业用途或大规模分发。

## 许可证

本仓库暂未声明开源许可证。在补充许可证之前，默认保留所有权利 —— 如需引用或分发，请先开 issue 联系。
