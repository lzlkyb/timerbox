import assert from "node:assert/strict";
import test from "node:test";
import { mismatchedWorkflowVersions, pinnedVersion } from "./toolchain-pin.mjs";

const toml = (channel) => `[toolchain]\nchannel = "${channel}"\ncomponents = ["rustfmt", "clippy"]\n`;

test("从 rust-toolchain.toml 读出 channel", () => {
  assert.equal(pinnedVersion(toml("1.96.0")), "1.96.0");
});

test("没有 channel 字段时返回 null", () => {
  assert.equal(pinnedVersion("[toolchain]\n"), null);
});

test("workflow 里全部一致时没有问题", () => {
  const workflow = [
    "      - uses: dtolnay/rust-toolchain@1.96.0",
    "        with:",
    "          components: rustfmt, clippy",
    "      - uses: dtolnay/rust-toolchain@1.96.0",
  ].join("\n");
  assert.deepEqual(mismatchedWorkflowVersions(workflow, "1.96.0"), []);
});

// 这是这条检查存在的唯一理由：stable 是滚动标签，本地与 CI 拿到的不是同一快照
test("一处写 stable、一处写具体版本时能报出行号", () => {
  const workflow = [
    "      - uses: dtolnay/rust-toolchain@stable",
    "      - uses: dtolnay/rust-toolchain@1.96.0",
    "      - uses: dtolnay/rust-toolchain@1.95.0",
  ].join("\n");
  assert.deepEqual(mismatchedWorkflowVersions(workflow, "1.96.0"), [
    { line: 1, found: "stable" },
    { line: 3, found: "1.95.0" },
  ]);
});
