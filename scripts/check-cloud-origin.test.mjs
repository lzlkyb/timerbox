import assert from "node:assert/strict";
import test from "node:test";
import { problemsWith } from "./check-cloud-origin.mjs";

test("真实 https 地址通过", () => {
  assert.deepEqual(problemsWith("https://timerbox.mydomain.cn"), []);
  // 末尾斜杠是合法的站点根
  assert.deepEqual(problemsWith("https://timerbox.mydomain.cn/"), []);
});

test("没设或只有空白时拦住", () => {
  assert.equal(problemsWith(undefined).length, 1);
  assert.equal(problemsWith("").length, 1);
  assert.equal(problemsWith("   ").length, 1);
  assert.match(problemsWith("")[0], /没有设置/);
});

// 这是这个脚本存在的唯一理由：示例域名永远不会解析，用户看到的是 DNS 错误
test("示例域名拦住", () => {
  for (const origin of [
    "https://timerbox.example.com",
    "https://foo.example.com",
    "https://example.org",
  ]) {
    const problems = problemsWith(origin);
    assert.equal(problems.length, 1, origin);
    assert.match(problems[0], /示例域名/, origin);
  }
});

test("http 拦住：默认地址必须是 https", () => {
  const problems = problemsWith("http://timerbox.mydomain.cn");
  assert.equal(problems.length, 1);
  assert.match(problems[0], /https/);
});

test("带路径或参数拦住：客户端会往上拼 /api", () => {
  assert.match(problemsWith("https://timerbox.mydomain.cn/api")[0], /路径/);
  assert.match(problemsWith("https://timerbox.mydomain.cn/?x=1")[0], /路径/);
});

test("不是 URL 时给出可读原因", () => {
  assert.match(problemsWith("timerbox.mydomain.cn")[0], /不是合法 URL/);
});

// 故意放一个像但不同的域名：不能因为 contains("example") 就误杀真域名
test("名字里带 example 的真域名不被误判", () => {
  assert.deepEqual(problemsWith("https://examplecloud.cn"), []);
  assert.deepEqual(problemsWith("https://myexample.com"), []);
});
