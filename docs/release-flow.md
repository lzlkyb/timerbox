# 发版链路

从打 tag 到用户能下载，一共四段。每一段都只负责一类失败，出问题时先看是哪一段红的。

```
本地 npm run release
      │
      ├── CHANGELOG 硬闸（不合格一个字节都不动）
      ├── commit --only + tag + push origin/gitee
      │
      ▼
pre-push 十项门禁（本机）
      │
      ▼
CI: preflight ──┬── check（Windows 全量门禁，含浏览器 e2e）──┐
     （20 秒）  ├── mac（macOS 原生代码门禁）              ├──▶ publish ──▶ gitee-mirror
                ├── release-windows（打包 + 装一遍冒烟）    │   （草稿→核对→公开）
                └── release-macos（universal + ad-hoc 签名）──┘
```

验证与构建**并行**，靠 `publish` 的 `needs` 卡住；`gitee-mirror` 排在发布之后，失败只影响国内通道。

## 一、本地：`npm run release`

```bash
npm run release -- --patch          # 0.2.2 → 0.2.3
npm run release -- --patch --dry-run
npm run release -- --minor --yes
npm run release -- --patch --force --min 0.2.3   # 强制更新
```

做的事，顺序不能换：

1. **校验 `[Unreleased]`**（`check-release-notes.mjs`）。不合格直接退出，**不改任何文件** ——
   避免留下「版本号已 bump、说明却没写」的半成品。
2. 把 `[Unreleased]` 改成 `## [x.y.z] - 日期`，原样保留内容。
3. README 版本表插一行（摘要复用 `### 更新摘要`）。
4. 写 `release-policy.json`。**不带 `--force` 时每次都重写成 `{ enforced: false }`** ——
   「上次发过强制、这次忘了关」不可能发生。
5. Cargo.toml 改版本（唯一真源）→ `sync-version.mjs` 同步另两处 → 重新生成 `changelog.generated.ts`。
6. 门禁：tsc / vitest / cargo test / clippy。
7. `git commit --only -- <8 个文件>` → tag → push origin → push gitee。

> **`--only` 不能去掉。** 不带它时 git 会把整个暂存区一起提交，另一个会话刚 `git add`
> 的文件会混进发版提交，事后极难拆。发版开始前也会检查暂存区，脏了直接中止。

## 二、本地门禁：pre-push

十项，按「失败越快越靠前」排：工具链版本 → 更新日志 → 更新历史生成物 → 版本号一致 →
脚本回归 → fmt → tsc → vitest → clippy → cargo test。

**快通道**：发版要推两个远端（origin、gitee），推的是同一组提交。第一次跑过 clippy 与
cargo test 之后，第二次只跑前八项（约 1 分钟），省 5~6 分钟。`release.mjs` 自己跑完门禁后
会把本次提交与 tag 的签名记进 `.git/timerbox-prepush-verified`，所以发版脚本的两次 push
直接走快通道，不会在推之前再白跑一遍。

只看两个条件：**同一组 sha** + **已跟踪文件没有未提交改动**。工作区脏时 `cargo test`
验的是脏状态，不能给提交背书，自动退回全量。未跟踪文件（草稿、临时产物）不阻塞。

记录在 `.git/timerbox-prepush-verified`，不跨机器、不进版本库。

## 三、CI

### preflight（仅 tag，约 20 秒）

三条断言，全在编译之前：

1. tag 指向的提交在默认分支历史内（`git merge-base --is-ancestor`）
2. 三处版本号一致，且等于 tag（`scripts/preflight-release.mjs`）
3. `CHANGELOG.md` 有这一版，且整段通过用户向门禁

这一步存在的原因是：`--no-verify`、开发分支打 tag、手改版本号都能绕过本地检查。
绕过去之后要么白烧十分钟编译，要么**静默发一份版本号对不上 tag 的产物** —— 客户端
拿它做版本比较，从此收不到更新。

### check / mac / release-windows / release-macos

四个 job 在 tag 时**同时启动**：

- `check`：Windows 全量门禁（fmt/clippy/test/tsc/vitest + 签到浏览器 e2e）
- `mac`：macOS 原生代码门禁。`mac_window` / `window_guard` 的 mac 分支在 Windows 上被
  `cfg` 跳过，不单独跑一台 mac 等于没验过
- `release-windows`：打包 → 生成清单 → 验签 → **装一遍冒烟**
- `release-macos`：universal 包 → ad-hoc 签名（无 Apple 证书、不公证）→ 四项硬校验 → 上传
  仅出 `.app` 与 `.app.tar.gz`，不出 DMG。签名路线与代价见 [mac-release.md](mac-release.md)

> 装一遍冒烟（`.github/scripts/windows-release-smoke.ps1`）验的是「用户双击之后会发生什么」：
> 静默安装 → 读 PE 的 ProductVersion → 启动后观察 8 秒仍在运行。WebView2 缺失、签名后
> 二进制损坏这类问题，在「构建成功」里是看不出来的。

### publish

只在推送版本 tag 且 `preflight`、`check`、`cloud`、`e2e`、`mac`、`release-windows`、`release-macos` 全部成功后运行。

1. 下载四个 artifact，合并双平台清单（`generate-updater-json.mjs --combine`）
2. 生成 Gitee 镜像清单（由合并后的主清单生成，只搬 Windows 会让 mac 用户没镜像）
3. `verify-update-artifacts.mjs --require windows-x86_64,darwin-aarch64,darwin-x86_64`
4. 生成 Release 正文（CHANGELOG 用户向段，不是 commit 列表）
5. **先建草稿上传 → 逐个核对 name+size → 才 `--draft=false --latest`**

> 为什么分两段：一次性公开时附件少传一个不会报错（glob 无匹配被静默忽略），用户看到的
> 却是「已发布、装了会 404」。核对不过就停在草稿，不对外。
>
> 顺带挡住降级：已存在更高版本的 latest 时拒绝把旧 tag 设回 latest。

### gitee-mirror

`needs: publish`，重新下载产物、合并清单、调 Gitee API 上传附件并写 `releases` 分支。

**不许加 `continue-on-error`。** 它会把 `exit 1` 记成 success，测试过：查产物时被这个
假绿误导了整整一轮。国内用户的第 1 更新源读到旧清单会判「已是最新」而不报错，必须红。

未配置 `GITEE_TOKEN` 时打印 warning 并跳过（这是「没开这个能力」，不是「失败」）。

### retry-release（仅默认分支）

`build` 结束后自动检查：只有「零 failure + 有 cancelled」的运行才重跑被取消的 job，
最多 3 次尝试（判定在 `scripts/retry-release.mjs`，有单测）。macOS runner 容量不足
把打包 job 取消时不至于白等 15 分钟再人工 rerun。

### warm-windows / warm-macos

默认分支 push 时用 release 形态编一遍，给 tag 构建预热。GitHub 缓存按 ref 隔离，
tag 读不到别的 tag 的缓存，不预热就每次冷编译。

读不到缓存只是回到冷启动，正确性不受影响。

## 四、三件不能动的事

1. **`updater.json` 只能由一个地方写**。两个平台各自生成会静默互相覆盖，被覆盖那端的
   用户再也检测不到更新，而且不报错。所以清单合并只在 `publish`。
2. **`continue-on-error` 不许用在发布链上**。假绿比红贵。
3. **`publish` 的 `needs` 里不许加 `always()`**。job 级 `if` 一旦出现函数调用就不再隐含
   `success()`，依赖失败时发布会照跑，等于把未验证的产物发出去。

## 五、失败对照

| 现象 | 先看哪里 |
|---|---|
| 20 秒就红 | `preflight`：版本号、tag 归属、CHANGELOG 段 |
| 构建成功但用户装不上 | `release-windows` 的「安装版冒烟」；mac 看 `verify-mac-release.mjs` |
| Release 里缺附件 | `publish` 的「核对附件」日志，缺哪个名字直接写着 |
| 国内用户收不到更新 | `gitee-mirror`（红就是没发出去，不要当绿灯） |
| 用户点更新 404 | 清单 URL 与 Release 附件名是否一致；DMG 绝不能进清单 |
| 版本装上去不对 | 三处版本号 + tag 是否一致，看 `preflight` 输出 |
