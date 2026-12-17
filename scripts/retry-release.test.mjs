import assert from "node:assert/strict";
import test from "node:test";
import { shouldRetry } from "./retry-release.mjs";

test("只有「零失败 + 有取消 + 未超次数」才自动重跑", () => {
  assert.equal(shouldRetry({ failed: 0, cancelled: 1, attempt: 1 }).action, "rerun");
  assert.equal(shouldRetry({ failed: 0, cancelled: 2, attempt: 2 }).action, "rerun");
});

test("有真实失败的 job 就不重跑：容量取消不会把失败一起带成 cancelled", () => {
  const v = shouldRetry({ failed: 1, cancelled: 1, attempt: 1 });
  assert.equal(v.action, "stop");
  assert.match(v.reason, /真实失败/);
});

test("没有被取消的 job 不重跑", () => {
  assert.equal(shouldRetry({ failed: 0, cancelled: 0, attempt: 1 }).action, "stop");
});

test("达到尝试上限就停，避免 runner 持续无容量时无限重跑", () => {
  assert.equal(shouldRetry({ failed: 0, cancelled: 1, attempt: 3 }).action, "stop");
  assert.equal(shouldRetry({ failed: 0, cancelled: 1, attempt: 4, maxAttempts: 5 }).action, "rerun");
});

test("缺省值/非法值按「第 1 次尝试」处理，不会因为参数为空就误重跑", () => {
  assert.equal(shouldRetry({}).action, "stop");
  assert.equal(shouldRetry({ failed: "0", cancelled: "1" }).action, "rerun");
});
