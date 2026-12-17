# macOS 发布

macOS 版和 Windows 走同一条 tag 触发的流水线，但**默认不发**：发版时会询问是否包含 macOS，
选是则同一次构建一起打 mac 包；没选则在已有 tag 上用 `npm run release:mac -- --tag vX.Y.Z`
单独补发。**当前使用 ad-hoc 签名，不做 Apple Developer 签名与公证。**

---

## 一、当前路线：ad-hoc（不需要任何 Apple 账号）

| 项 | 值 |
|---|---|
| 签名身份 | `bundle.macOS.signingIdentity = "-"`（ad-hoc，无证书） |
| 需要的 Secret | 只要 `TAURI_SIGNING_PRIVATE_KEY` |
| **不需要**的 | `APPLE_CERTIFICATE` / `APPLE_CERTIFICATE_PASSWORD` / `APPLE_SIGNING_IDENTITY` / `APPLE_ID` / `APPLE_PASSWORD` / `APPLE_TEAM_ID` / `KEYCHAIN_PASSWORD` |
| 产物 | `TimerBox.app` + `.app.tar.gz` + `.app.tar.gz.sig`（**不出 DMG**） |
| 架构 | universal（arm64 + x86_64 同一份） |

> 两套签名别混：`TAURI_SIGNING_PRIVATE_KEY` 是 **minisign**，给自动更新验签用，
> 和 Apple 代码签名完全无关。它是唯一必需的密钥。

### 代价（必须知情）

ad-hoc 包没有 Apple 公证，经浏览器/网盘下载后会被 Gatekeeper 拦一次。用户首次安装放行一次即可：

```bash
xattr -dr com.apple.quarantine /Applications/TimerBox.app
```

或 系统设置 → 隐私与安全性 → 「仍要打开」。**macOS 15 起「右键 → 打开」已失效。**

自动更新不受影响：更新器直接解压替换 `.app`，不经浏览器，新包不带隔离属性。所以只需首次放行一次。

### 什么时候该切回真签名

满足任一条件就值得花 US$99/年 上 Developer ID + 公证：

- 真实 mac 用户 ≥ 10 人
- 要上架 App Store
- Gatekeeper 相关问题成为主要抱怨

切换步骤见第五节。

---

## 二、发版时发生什么

打 `v*` tag 后（默认只发 Windows）：

```
preflight（20 秒，读 tag 注解里有没有 macos=true）
  ├── release-windows  →  NSIS exe + sig + updater.json（只含 windows 条目）
  └── release-macos    →  仅 macos=true 时跑：universal .app（ad-hoc）+ .app.tar.gz + sig
                          →  校验更新签名密钥 → 构建 → verify-mac-release
        ↓
publish（ubuntu）
  [mac 时] 合并两份清单 → 生成 Gitee 镜像清单 → 校验（默认仅 windows，mac 时三平台）→ 发 Release → 同步 Gitee
```

补发 macOS（不改已有 Windows 附件）：

```bash
npm run release:mac -- --tag v0.3.2
# = gh workflow run build.yml --ref v0.3.2 -f macos=true
```

`release-macos` 在 tag 上构建，`publish-macos` 取回该 tag 已有 Release 的 Windows 产物与清单，
与本次 mac 清单合并、校验三平台齐全后上传 mac 包（4 个附件）并同步 Gitee 清单。

> mac 默认不发时，清单里没有 `darwin-*` 条目。新版客户端（`is_platform_missing`）把这
> 当成「当前平台暂无更新」；**v0.3.1 及更早的 mac 客户端**仍会显示「检查更新失败」，
> 等下一次带修复的 mac 版本发布后恢复。

mac job 的关键步骤：

```bash
# 1. universal：一次构建同时覆盖 Apple Silicon 与 Intel
#    不传任何 APPLE_* 环境变量 —— 传了可能让 tauri 走进真签名分支
npx tauri build --target universal-apple-darwin --bundles app

# 2. 清单里的平台条目由 lipo 读出真实架构：
#    universal → darwin-aarch64 + darwin-x86_64 两条，指向同一个 .app.tar.gz
node scripts/generate-updater-json.mjs --target universal-apple-darwin --out dist/updater-darwin.json

# 3. 验 ad-hoc 签名完整 + 两个架构都在 + 更新包与签名齐全
node scripts/verify-mac-release.mjs
```

产物位置（universal 构建不在 `target/release` 下）：

```
src-tauri/target/universal-apple-darwin/release/bundle/macos/
  TimerBox.app
  TimerBox.app.tar.gz        ← 自动更新用的包
  TimerBox.app.tar.gz.sig
```

**不出 DMG。** dmg 从未在任何一轮 CI 里构建验证过，多一个未验证的产物等于多一个
「用户装了打不开」的来源。Release 里给 `.app.tar.gz`，解压即得 App。

---

## 三、`verify-mac-release.mjs` 查什么

默认 ad-hoc 模式（不加参数）：

| 检查 | 命令 | 失败意味着 |
|---|---|---|
| 签名完整 | `codesign --verify --deep --strict` | 内部有二进制没签上，或包被改动过 |
| 确实 ad-hoc | `codesign -dv` 里 `flags` 含 `adhoc` | 配置漂了，或被 `APPLE_*` 环境变量换成了真签名 |
| universal | `lipo -info` 含 `arm64` 与 `x86_64` | 少一个架构，对应架构的用户装不上 |
| 更新包 | `.app.tar.gz` 与 `.sig` 都存在 | updater 通道断了 |
| `spctl` | 只打印，**不作判据** | — |

**`spctl` 为什么不当判据**：它判的是「能否通过公证策略」，ad-hoc 包永远过不了，
清掉隔离属性后依然 `rejected`。但 Gatekeeper 实际只拦带 `com.apple.quarantine` 的包。
cc-bridge 已在真实 macOS 上用「带/不带隔离属性各启动一次」实测过这一点。

加 `--strict` 会切回 Developer ID + 公证那套断言（要求 `Authority=Developer ID Application`、
`spctl accepted`、`stapler validate` 通过、DMG 存在）。

---

## 四、本机验收（发布后）

```bash
# 1. 下载 .app.tar.gz，解压，拖进 /Applications
tar -xzf TimerBox_<版本>_universal.app.tar.gz -C ~/Downloads
cp -R ~/Downloads/TimerBox.app /Applications/

# 2. ad-hoc 签名能验过（这是唯一必须成立的项）
codesign --verify --deep --strict --verbose=2 /Applications/TimerBox.app
#    期望：无输出（成功）

codesign -dv --verbose=4 /Applications/TimerBox.app 2>&1 | grep -i adhoc
#    期望：flags=0x2(adhoc)

# 3. spctl 会报 rejected —— 这是预期的，不是故障
spctl --assess --type exec /Applications/TimerBox.app
#    期望：rejected …… 忽略

# 4. 真实启动一次（唯一有意义的结论）
xattr -dr com.apple.quarantine /Applications/TimerBox.app
open /Applications/TimerBox.app
#    期望：正常起来，界面不是白屏
```

自动更新另验：装上一版 → 应用内检查更新 → 下载 → 重启后「设置 → 关于」里版本号应为新版。

---

## 五、以后要切真签名怎么做

1. `src-tauri/tauri.conf.json` 把 `"signingIdentity": "-"` 换成真实 identity（或删掉用环境变量传入）
2. 按 Apple 流程导出 `Developer ID Application` 证书 → base64 → 写入 `APPLE_CERTIFICATE`
3. 配齐其余 Secret：

   ```bash
   gh secret set APPLE_CERTIFICATE < cert.b64
   gh secret set APPLE_CERTIFICATE_PASSWORD
   gh secret set APPLE_SIGNING_IDENTITY    # "Developer ID Application: 你的名字 (TEAMID)" 整串照抄
   gh secret set APPLE_ID                  # Apple 账号邮箱
   gh secret set APPLE_PASSWORD            # App 专用密码（不是主密码）
   gh secret set APPLE_TEAM_ID             # 10 位 Team ID
   gh secret set KEYCHAIN_PASSWORD         # 随便一串随机字符，只用于 CI 临时钥匙串
   ```

   取 Team ID 与导出证书：

   ```bash
   security find-identity -v -p codesigning
   # "Developer ID Application: 你的名字 (ABCDE12345)"
   #                                              ^^^^^^^^^ 这就是 Team ID
   ```

   App 专用密码在 [appleid.apple.com](https://appleid.apple.com) → 登录与安全 → App 专用密码。

4. `.github/workflows/build.yml` 的 `release-macos` 恢复「导入签名证书」步骤，构建时传 `APPLE_*` 环境变量
5. `verify-mac-release.mjs` 调用时加 `--strict`
6. 若需要 DMG：`--bundles app,dmg`，strict 模式会连 DMG 一起校验

脚本已支持两种模式，不需要改代码逻辑。

---

## 六、常见失败

| 现象 | 原因 | 处理 |
|---|---|---|
| 用户报告「已损坏，移到废纸篓」 | ad-hoc + 带 quarantine 属性（**预期行为**） | 让用户执行 `xattr -dr com.apple.quarantine`，或走系统设置「仍要打开」 |
| 用户说「右键 → 打开」不管用 | macOS 15 起该入口已移除 | 只能走系统设置那条，或命令行 xattr |
| `codesign --verify` 失败 | 包被改动过，或 Info.plist 与二进制不匹配 | 重跑该 tag 的 mac job |
| 脚本报「不是 ad-hoc 签名」 | 环境里混入了 `APPLE_*`，tauri 走了真签名分支 | 检查 job 的 `env`，不该有任何 `APPLE_*` |
| 报「缺 arm64/x86_64 slice」 | 不是 universal 构建 | 确认用了 `--target universal-apple-darwin` |
| `lipo` 读不出架构，清单只写一条平台 | app 名与内部二进制名不一致（`TimerBox.app` 里装的是 `timerbox`） | 已修：`appBinaryPath()` 从 Info.plist 读 `CFBundleExecutable` |
| WebView 白屏 / 主进程正常但界面无反应 | entitlements 缺 `com.apple.security.cs.allow-jit` | 用仓库里的 `src-tauri/entitlements.plist` |

---

## 七、还没覆盖的

- **Mac App Store**：需要 `Mac App Distribution` 证书、App Sandbox、pkg 打包，和现在这条分发路线是两套东西。
- **mac 专属图标目视确认**：`.icns` 已由 `tauri icon` 生成并打进包；菜单栏用单色 template（`icons/tray-template.png`），在真机深浅色菜单栏下需要肉眼确认一次大小。
- **Intel 实机**：universal 包的两个 slice 由 `lipo` 验证存在，但没有 Intel Mac 做过真机安装验证。
