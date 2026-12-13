#!/usr/bin/env node
/**
 * check-cloud-origin.mjs — 发布构建必须把官方云端地址编译进去。
 *
 * ## 为什么需要它
 *
 * `src-tauri/src/cloud/store.rs` 里的默认地址是编译期常量：
 * `option_env!("TIMERBOX_CLOUD_ORIGIN")`。没设就退回示例域名
 * `https://timerbox.example.com` —— 一个不存在的域名。装出来的客户端点
 * 「测试连接」，用户收到的是 DNS 解析失败，看起来像产品坏了，而且没有任何
 * 日志会提到「你忘了传环境变量」。
 *
 * 这属于「静默降级」：构建成功、签名成功、冒烟测试只验版本号与进程能否启动，
 * 全都发现不了。只能在这里拦。
 *
 * ## 两种失败
 *
 *  1. 变量没设 / 只有空白 → 错误
 *  2. 值是示例域名（`*.example.com`）或不是 https → 错误
 *
 * 本地开发包不需要跑这个脚本；它只挂在发布路径上（CI 构建步骤、`npm run release`）。
 *
 * ## 用法
 *
 *   TIMERBOX_CLOUD_ORIGIN=https://cloud.example.cn node scripts/check-cloud-origin.mjs
 *   node scripts/check-cloud-origin.mjs --value https://cloud.example.cn   # 便于测试
 */
import process from "node:process";

/** 示例域名：RFC 2606 保留给文档用，永远不会有真服务。 */
const PLACEHOLDER_HOSTS = ["example.com", "example.net", "example.org", "timerbox.example.com"];

/**
 * 校验一个地址能否作为发布包的默认云端地址。
 *
 * 返回问题描述数组：空数组 = 可以发布。
 */
export function problemsWith(origin) {
  const value = (origin ?? "").trim();
  if (!value) {
    return ["TIMERBOX_CLOUD_ORIGIN 没有设置：装出来的客户端会指向示例域名"];
  }
  let url;
  try {
    url = new URL(value);
  } catch {
    return [`TIMERBOX_CLOUD_ORIGIN 不是合法 URL：${value}`];
  }
  const problems = [];
  if (url.protocol !== "https:") {
    problems.push(`TIMERBOX_CLOUD_ORIGIN 必须是 https，现在是 ${url.protocol}//`);
  }
  const host = url.hostname.toLowerCase();
  if (PLACEHOLDER_HOSTS.some((p) => host === p || host.endsWith(`.${p}`))) {
    problems.push(`TIMERBOX_CLOUD_ORIGIN 还是示例域名（${host}），改成一个真实可达的地址`);
  }
  // 带路径或参数时，客户端拼 `/api/meta` 会拼到路径后面去
  if (url.pathname !== "/" || url.search || url.hash) {
    problems.push("TIMERBOX_CLOUD_ORIGIN 只能填站点地址，不要带路径、参数或锚点");
  }
  return problems;
}

const direct = process.argv[1] && process.argv[1].endsWith("check-cloud-origin.mjs");
if (direct) {
  const flag = process.argv.indexOf("--value");
  const origin = flag >= 0 ? process.argv[flag + 1] : process.env.TIMERBOX_CLOUD_ORIGIN;
  const problems = problemsWith(origin);
  if (problems.length) {
    console.error(`❌ 云端地址不能用于发布：\n  ${problems.join("\n  ")}`);
    console.error(
      "\n  发布构建请这样传：TIMERBOX_CLOUD_ORIGIN=https://你的域名 npx tauri build\n" +
        "  （Windows 与 macOS 两个产物都要带，否则对应平台的用户连不上）",
    );
    process.exit(1);
  }
  console.log(`✅ 默认云端地址可用于发布：${origin.trim()}`);
}
