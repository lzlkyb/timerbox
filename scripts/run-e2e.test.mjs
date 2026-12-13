import assert from "node:assert/strict";
import test from "node:test";
import { numericArg } from "./run-e2e.mjs";

test("没给参数就用默认值", () => {
  assert.equal(numericArg([], "attempts", 2), 2);
});

test("取得到 --name=值", () => {
  assert.equal(numericArg(["--attempts=3"], "attempts", 2), 3);
  assert.equal(numericArg(["--deadline=60"], "deadline", 900), 60);
});

test("写错了也退回默认值，不让 0 或 NaN 变成「跑零轮就算通过」", () => {
  assert.equal(numericArg(["--attempts=0"], "attempts", 2), 2);
  assert.equal(numericArg(["--attempts=abc"], "attempts", 2), 2);
  assert.equal(numericArg(["--attempts=-1"], "attempts", 2), 2);
  assert.equal(numericArg(["--other=5"], "attempts", 2), 2);
});
