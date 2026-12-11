#!/usr/bin/env node
/** CI 本机全链路：真实发布包+签名 → 回环清单 → 客户端竞速/验签/缓存读回。绝不安装。 */
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createServer } from "node:http";
import { spawn } from "node:child_process";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const manifest = JSON.parse(fs.readFileSync(path.join(root, "dist/updater.json"), "utf8"));
const entry = manifest.platforms["windows-x86_64"];
const filename = decodeURIComponent(path.posix.basename(new URL(entry.url).pathname));
const installer = path.join(root, "src-tauri/target/release/bundle/nsis", filename);
const bytes = fs.readFileSync(installer);
const exe = process.argv[2] || path.join(root, "src-tauri/target/release/timerbox.exe");
let port;
const server = createServer((req, res) => {
  if (req.url === "/updater.json") {
    res.setHeader("content-type", "application/json");
    res.end(JSON.stringify({ ...manifest, platforms: {
      "windows-x86_64": { ...entry, url: `http://127.0.0.1:${port}/installer.exe` },
    } }));
  } else if (req.url === "/installer.exe") {
    const offset = Number(/^bytes=(\d+)-$/.exec(req.headers.range || "")?.[1] || 0);
    if (offset >= bytes.length) { res.writeHead(416); res.end(); return; }
    res.setHeader("accept-ranges", "bytes");
    res.setHeader("content-length", bytes.length - offset);
    if (offset > 0) {
      res.statusCode = 206;
      res.setHeader("content-range", `bytes ${offset}-${bytes.length - 1}/${bytes.length}`);
    }
    res.end(bytes.subarray(offset));
  } else { res.writeHead(404); res.end(); }
});
try {
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  port = server.address().port;
  const child = spawn(exe, ["--verify-update-channel"], {
    cwd: root, windowsHide: true,
    env: { ...process.env, TIMERBOX_UPDATE_ENDPOINT: `http://127.0.0.1:${port}/updater.json` },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let output = "";
  child.stdout.on("data", (b) => { output += b; process.stdout.write(b); });
  child.stderr.on("data", (b) => process.stderr.write(b));
  const timer = setTimeout(() => child.kill(), 120_000);
  let code;
  try {
    code = await new Promise((resolve, reject) => {
      child.once("error", reject); child.once("close", resolve);
    });
  } finally { clearTimeout(timer); }
  if (code !== 0 || !output.includes("全链路通过")) {
    throw new Error(`更新通道验证未完整通过（exit=${code}）`);
  }
} finally {
  server.closeAllConnections();
  await new Promise((resolve) => server.close(resolve));
}
