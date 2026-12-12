#!/usr/bin/env node
/**
 * 本地假更新服务器：不发版也能完整联调整条更新链路。
 *
 * ## 为什么必须有
 *
 * 更新链路的失败模式几乎全在「边角」：清单平台 key 写错、签名对不上、URL 404、
 * 进度回调不触发。这些在真发版时才发现，代价是发一个坏版本给用户。
 * 有了假服务器，`timerbox.exe` 指向 localhost 就能跑完全流程。
 *
 * ## 用法
 *
 *   1. 造一个假产物（不需要真的 tauri build，几秒完成）：
 *        node scripts/fake-update-server.mjs --make-fixture 9.9.9
 *
 *   2. 起服务：
 *        node scripts/fake-update-server.mjs
 *
 *   3. 让客户端指向它（变量给的是**完整的清单 URL**，不是目录前缀）：
 *        set TIMERBOX_UPDATE_ENDPOINT=http://127.0.0.1:8899/updater.json
 *        timerbox.exe
 *
 *      只有 debug 构建认这个变量；正常启动的发布版一概连真实的更新源。
 *      要用发布版产物验证链路，跑它的诊断入口：
 *        timerbox.exe --verify-update-channel
 *
 * 服务提供的路径：
 *   /updater.json          清单
 *   /update-policy.json    强制策略（可用 --enforce 生成）
 *   /update-policy.json.sig
 *   /TimerBox_<ver>_x64-setup.exe   安装包
 */
import { createServer } from "node:http";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const fixtureDir = join(root, ".fake-update");
const PORT = Number(process.env.PORT || 8899);
const KEY_PATH = join(root, ".keys", "timerbox.key");
const POLICY_PREFIX = "TimerBox update policy v1\n";

/** statSync 失败时返回「不是目录」的占位，让调用方走 404 而不是抛异常 */
function statSyncSafe(p) {
  try {
    return statSync(p);
  } catch {
    return { isDirectory: () => false };
  }
}

/**
 * 用项目私钥签名一个文件，返回 base64 签名（Tauri 需要的形式）。
 *
 * 安装包要带上 `version`：客户端开着 `requireSignedVersion`，签名里没有绑定版本的包
 * 会被直接拒掉。`tauri build` 会自动传，手工签名得自己给。
 */
function sign(file, version) {
  if (!existsSync(KEY_PATH)) {
    console.error(`❌ 找不到私钥 ${KEY_PATH}`);
    console.error("   先运行：npx tauri signer generate -w .keys/timerbox.key");
    process.exit(1);
  }
  // 直接调用本地 CLI 而不是 npx：Windows 上 npx 需要 .cmd 包装，
  // execFileSync 传 "npx" 会 ENOENT（已实测）。.bin/tauri 是跨平台可用的。
  const cli = join(
    root,
    "node_modules",
    ".bin",
    process.platform === "win32" ? "tauri.cmd" : "tauri",
  );
  execFileSync(
    cli,
    ["signer", "sign", file, ...(version ? ["--app-version", version] : [])],
    {
      cwd: root,
      encoding: "utf8",
      shell: process.platform === "win32",
      env: {
        ...process.env,
        TAURI_SIGNING_PRIVATE_KEY: readFileSync(KEY_PATH, "utf8"),
        TAURI_SIGNING_PRIVATE_KEY_PASSWORD:
          process.env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD || "",
      },
    },
  );
  // 命令本身把签名写到 <file>.sig，直接读比解析 stdout 稳（stdout 夹着提示文本）
  return readFileSync(`${file}.sig`, "utf8").trim();
}

/** 造一个假安装包 + 清单，模拟一次「发版」 */
function makeFixture(version) {
  mkdirSync(fixtureDir, { recursive: true });
  const exeName = `TimerBox_${version}_x64-setup.exe`;
  const exePath = join(fixtureDir, exeName);

  // 内容无所谓（几百 KB 便于观察进度条），但必须能被签名
  const payload = Buffer.alloc(300 * 1024);
  for (let i = 0; i < payload.length; i += 1) payload[i] = i % 251;
  writeFileSync(exePath, payload);

  const signature = sign(exePath, version);
  writeFileSync(`${exePath}.sig`, signature);

  const manifest = {
    version,
    notes: `假更新 ${version}：这是本地联调用的测试版本，不会真正安装。`,
    pub_date: new Date().toISOString(),
    platforms: {
      "windows-x86_64": {
        signature,
        url: `http://127.0.0.1:${PORT}/${encodeURIComponent(exeName)}`,
      },
    },
  };
  writeFileSync(join(fixtureDir, "updater.json"), `${JSON.stringify(manifest, null, 2)}\n`);

  console.log(`✅ 已生成假产物：`);
  console.log(`   ${exePath}  (${(payload.length / 1024).toFixed(0)} KB)`);
  console.log(`   ${join(fixtureDir, "updater.json")}`);
  console.log(`   sha256=${createHash("sha256").update(payload).digest("hex").slice(0, 16)}…`);
  console.log(`\n现在可以起服务：node scripts/fake-update-server.mjs`);
}

/** 生成强制策略（用于验证「不可关闭遮罩」路径） */
function makePolicy(minVersion, enforced) {
  const dir = fixtureDir;
  mkdirSync(dir, { recursive: true });
  const policy = {
    schema: 1,
    latestVersion: minVersion,
    minSupportedVersion: minVersion,
    enforced,
    message: "这是本地联调用的强制更新策略",
    updatedAt: new Date().toISOString(),
    // 给足有效期，否则一小时后测试就失效
    expiresAt: new Date(Date.now() + 86_400_000).toISOString(),
  };
  // 签名对象必须与服务端返回的正文完全一致：先定 pretty 正文，再签「前缀+正文」，
  // 不能签 compact JSON 却返回 pretty JSON，否则客户端验签必然失败。
  const policyBody = `${JSON.stringify(policy, null, 2)}\n`;
  const bodyPath = join(dir, "update-policy.raw");
  writeFileSync(bodyPath, Buffer.from(`${POLICY_PREFIX}${policyBody}`, "utf8"));

  const signature = sign(bodyPath);
  writeFileSync(join(dir, "update-policy.json"), policyBody);
  writeFileSync(join(dir, "update-policy.json.sig"), signature);

  console.log(`✅ 已生成策略 min=${minVersion} enforced=${enforced}`);
  console.log(`   注意：签名对象是「前缀+正文」，服务端会按同一拼法输出。`);
}

function serve() {
  if (!existsSync(join(fixtureDir, "updater.json"))) {
    console.error(`❌ ${fixtureDir}/updater.json 不存在`);
    console.error("   先运行：node scripts/fake-update-server.mjs --make-fixture 9.9.9");
    process.exit(1);
  }

  const server = createServer((req, res) => {
    const url = decodeURIComponent((req.url || "/").split("?")[0]);
    console.log(`[fake-update] ${req.method} ${url}`);

    // 策略：签名必须覆盖「前缀+正文」，所以这里读 raw 文件输出
    if (url === "/update-policy.json") {
      const raw = join(fixtureDir, "update-policy.raw");
      if (existsSync(raw)) {
        const buf = readFileSync(raw);
        // raw 里含前缀，但客户端期待的是「去掉前缀的 JSON + 单独 .sig」
        const text = buf.toString("utf8").slice(POLICY_PREFIX.length);
        res.writeHead(200, { "content-type": "application/json" });
        return res.end(text);
      }
    }
    if (url === "/update-policy.json.sig") {
      const sig = join(fixtureDir, "update-policy.json.sig");
      if (existsSync(sig)) {
        res.writeHead(200, { "content-type": "text/plain" });
        return res.end(readFileSync(sig));
      }
    }

    const file = join(fixtureDir, url.replace(/^\//, ""));
    // 必须排除目录：请求 `/` 时 join 得到 fixtureDir 本身，readFileSync 会抛
    // EISDIR 并**打死整个进程**（实测过，一次误请求就再也连不上）。
    // 联调工具不能因为一个畸形请求就退场。
    if (
      existsSync(file) &&
      !url.includes("..") &&
      !statSyncSafe(file).isDirectory()
    ) {
      const buf = readFileSync(file);
      const type = file.endsWith(".json")
        ? "application/json"
        : "application/octet-stream";
      res.writeHead(200, {
        "content-type": type,
        "content-length": buf.length,
      });
      // 大文件分块发，让客户端的进度回调真的被触发（否则测不到进度条）
      const chunk = 16 * 1024;
      let offset = 0;
      const tick = () => {
        if (offset >= buf.length) return res.end();
        res.write(buf.subarray(offset, offset + chunk));
        offset += chunk;
        setTimeout(tick, 8);
      };
      return tick();
    }

    res.writeHead(404, { "content-type": "text/plain" });
    res.end("not found");
  });

  server.listen(PORT, "127.0.0.1", () => {
    console.log(`\n假更新服务器已启动：http://127.0.0.1:${PORT}`);
    console.log(`清单地址：http://127.0.0.1:${PORT}/updater.json`);
    console.log(`\n让客户端指向它（完整的清单 URL）：`);
    console.log(`  PowerShell: $env:TIMERBOX_UPDATE_ENDPOINT="http://127.0.0.1:${PORT}/updater.json"; .\\timerbox.exe`);
    console.log(`  CMD:        set TIMERBOX_UPDATE_ENDPOINT=http://127.0.0.1:${PORT}/updater.json && timerbox.exe`);
    console.log(`  只有 debug 构建认这个变量；发布版产物请跑诊断入口：timerbox.exe --verify-update-channel`);
    console.log(`\nCtrl+C 退出\n`);
  });
}

// ---- 入口 ----
const args = process.argv.slice(2);
if (args.includes("--make-fixture")) {
  const idx = args.indexOf("--make-fixture");
  makeFixture(args[idx + 1] || "9.9.9");
} else if (args.includes("--make-policy")) {
  const idx = args.indexOf("--make-policy");
  const min = args[idx + 1] || "99.0.0";
  makePolicy(min, args.includes("--enforce"));
} else if (args.includes("--list")) {
  if (!existsSync(fixtureDir)) {
    console.log("还没有任何假产物");
  } else {
    for (const f of readdirSync(fixtureDir)) console.log(`  ${f}`);
  }
} else {
  serve();
}