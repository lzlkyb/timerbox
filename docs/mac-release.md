# macOS 发布

macOS 版和 Windows 走同一条 tag 触发的流水线，但多两道 Windows 上没有的门：**代码签名**与**公证（notarization）**。没有这两样，用户双击打开只会看到「TimerBox 已损坏，应移到废纸篓」——不是警告，是直接打不开。

这篇文档只讲「怎么把 mac 版发出去」，代码结构见 `docs/architecture.html`。

---

## 一、需要什么

| 项目 | 说明 | 成本 |
|---|---|---|
| Apple Developer Program | 个人或公司账号，才能签发 Developer ID 证书 | US$99 / 年 |
| Developer ID Application 证书 | 只能从上面那个账号签发。**不是** Mac App Distribution | 含在年费里 |
| App 专用密码 | 公证时用，避免把 Apple ID 主密码放进 Secret | 免费 |

没有 Apple Developer 账号就发不了 mac 版，没有绕过办法：ad-hoc 签名的包在别人机器上必然被 Gatekeeper 拦。

---

## 二、准备凭据

### 1. 导出证书

在**你自己的 mac** 上：

1. 打开「钥匙串访问」→ 左侧「我的证书」
2. 找到 `Developer ID Application: 你的名字 (TEAMID)`，右键 → 导出
3. 格式选 `.p12`，设一个密码（这个密码就是后面的 `APPLE_CERTIFICATE_PASSWORD`）
4. 转成 base64 单行：

```bash
base64 -i DeveloperID.p12 -o cert.b64
# 检查：应该是一行长字符串
wc -l cert.b64
```

### 2. 取 Team ID

```bash
security find-identity -v -p codesigning
# "Developer ID Application: 你的名字 (ABCDE12345)"
#                                              ^^^^^^^^^ 这一串就是 Team ID
```

### 3. 生成 App 专用密码

登录 [appleid.apple.com](https://appleid.apple.com) → 登录与安全 → App 专用密码 → 生成一个，记下这串 `xxxx-xxxx-xxxx-xxxx`。

### 4. 写入 GitHub Secrets

仓库 → Settings → Secrets and variables → Actions → New repository secret：

| Secret | 内容 |
|---|---|
| `APPLE_CERTIFICATE` | `cert.b64` 的完整内容（单行 base64） |
| `APPLE_CERTIFICATE_PASSWORD` | 导出 p12 时设的密码 |
| `APPLE_SIGNING_IDENTITY` | `Developer ID Application: 你的名字 (ABCDE12345)`，**整串照抄** |
| `APPLE_ID` | Apple 账号邮箱 |
| `APPLE_PASSWORD` | 上一步生成的 App 专用密码 |
| `APPLE_TEAM_ID` | 10 位 Team ID |
| `KEYCHAIN_PASSWORD` | 随便一串随机字符，只用于 CI 里的临时钥匙串 |

已有的 `TAURI_SIGNING_PRIVATE_KEY` / `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` 继续用：那是**更新包**的签名，和 Apple 的代码签名是两套，都要有。

用 `gh` 写：

```bash
gh secret set APPLE_CERTIFICATE < cert.b64
gh secret set APPLE_CERTIFICATE_PASSWORD
gh secret set APPLE_SIGNING_IDENTITY
gh secret set APPLE_ID
gh secret set APPLE_PASSWORD
gh secret set APPLE_TEAM_ID
gh secret set KEYCHAIN_PASSWORD
```

> 用 App Store Connect API Key 也能公证（`APPLE_API_KEY` / `APPLE_API_ISSUER` / `APPLE_API_KEY_PATH`），好处是改 Apple ID 密码不会失效。当前流水线用的是 Apple ID 这条更简单的路。

---

## 三、发版时发生什么

打 `v*` tag 后，流水线分三段跑：

```
check（Windows 门禁）
  ├── release-windows  →  NSIS exe + sig + updater.json（只含 windows 条目）
  └── release-macos    →  universal .app + .dmg + .app.tar.gz + sig
                          →  导入证书 → 构建 → 公证 → verify-mac-release
        ↓
publish（ubuntu）
  合并两份清单 → 生成 Gitee 镜像清单 → 三平台齐全校验 → 发 Release → 同步 Gitee
```

mac job 的关键步骤：

```bash
# 1. universal：一次构建同时覆盖 Apple Silicon 与 Intel
npx tauri build --target universal-apple-darwin --bundles app,dmg

# 2. 清单里的平台条目由 lipo 读出真实架构：
#    universal → darwin-aarch64 + darwin-x86_64 两条，指向同一个 .app.tar.gz
node scripts/generate-updater-json.mjs --target universal-apple-darwin --out dist/updater-darwin.json

# 3. 签名/公证不合格就断在这里，不发布
node scripts/verify-mac-release.mjs
```

产物位置（universal 构建不在 `target/release` 下）：

```
src-tauri/target/universal-apple-darwin/release/bundle/macos/
  TimerBox.app
  TimerBox.app.tar.gz        ← 自动更新用的包
  TimerBox.app.tar.gz.sig
  TimerBox_<版本>_universal.dmg
```

---

## 四、`verify-mac-release.mjs` 到底查什么

它调用系统工具，逐项判定，任何一项不过就退出 1：

| 检查 | 命令 | 失败意味着 |
|---|---|---|
| 签名完整 | `codesign --verify --deep --strict` | 内部有二进制没签上，或包被改动过 |
| 签发者 | `codesign -dv` 里含 `Authority=Developer ID Application` | 用了 ad-hoc 或错误类型证书 |
| Gatekeeper | `spctl --assess --type exec` | 没公证，或公证被拒 |
| 票据装订 | `xcrun stapler validate` | 公证过了但票据没 staple，断网首次启动会失败 |

这一步存在的理由：`tauri build` 在没配签名时**照样会产出 .app 和 DMG**，只是没有有效签名。不查就等于把「打不开的包」发出去。

---

## 五、本机验收（发布后）

```bash
# 1. 下载 DMG，挂载，拖进 /Applications
# 2. 验签名与公证
codesign --verify --deep --strict --verbose=2 /Applications/TimerBox.app
spctl --assess --type exec --verbose=4 /Applications/TimerBox.app
#    期望：accepted / source=Notarized Developer ID
xcrun stapler validate /Applications/TimerBox.app
#    期望：The validate action worked!

# 3. 断网启动一次（验证票据真的装订了）
```

首次打开会弹「TimerBox 是从互联网下载的 App，确定要打开吗？」——这是公证通过后的正常提示。看到「已损坏」说明公证这一环没成立。

自动更新另验：装上一版 → 应用内检查更新 → 下载 → 重启后 `about` 里版本号应为新版。

---

## 六、常见失败

| 现象 | 原因 | 处理 |
|---|---|---|
| `spctl` 报 `source=Unnotarized Developer ID` | 公证凭据没配上，或 `tauri build` 没拿到 `APPLE_ID` | 检查 Secret 名字拼写（大小写敏感） |
| 构建日志里 `notarytool` 401 | App 专用密码错，或用了主密码 | 重新生成 App 专用密码 |
| `signing identity "..." not found` | p12 没导入成功，或 identity 字符串与证书不完全一致 | 本机 `security find-identity -v -p codesigning` 对照 |
| WebView 白屏 / 主进程正常但界面无反应 | entitlements 缺 `com.apple.security.cs.allow-jit` | 用仓库里的 `src-tauri/entitlements.plist` |
| `stapler validate` 失败但 spctl 通过 | 公证完成但没 staple（网络抖动） | 重跑该 tag 的 mac job |
| CI 卡在公证十几分钟 | Apple 公证排队，正常 | 首次公证通常 5–15 分钟 |

---

## 七、还没覆盖的

- **Mac App Store**：需要 `Mac App Distribution` 证书、App Sandbox、pkg 打包，和现在这条 Developer ID 分发路线是两套东西。
- **mac 专属图标**：`.icns` 已由 `tauri icon` 生成并打进包；菜单栏用的是单色 template（`icons/tray-template.png`），在真机深浅色菜单栏下需要目视确认一次大小是否合适。
- **Gitee 镜像不含 DMG**：只同步更新通道用的 `.app.tar.gz` 与签名。Gitee 大文件限制多，DMG 走 GitHub Release。
