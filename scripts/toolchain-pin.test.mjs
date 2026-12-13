import assert from "node:assert/strict";
import test from "node:test";
import {
  mismatchedDockerfileVersions,
  mismatchedWorkflowVersions,
  pinnedVersion,
} from "./toolchain-pin.mjs";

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

test("Dockerfile 里一致时没有问题", () => {
  const dockerfile = [
    "FROM rust:1.96.0-bookworm AS build",
    "RUN cargo build --release --locked",
    "FROM debian:bookworm-slim",
  ].join("\n");
  assert.deepEqual(mismatchedDockerfileVersions(dockerfile, "1.96.0"), []);
});

// 云端以前用的就是 rust:1-bookworm：Docker 解析成当天最新的 1.x，而 CI 跑 1.96.0。
// 这种漂移只在 docker build 那一刻暴露，且报错往往像代码问题。
test("rust:1-bookworm 这种滚动标签算不一致", () => {
  const dockerfile = [
    "# 注释行里的 FROM rust:1.0 不该算",
    "FROM rust:1-bookworm AS build",
    "FROM debian:bookworm-slim",
  ].join("\n");
  assert.deepEqual(mismatchedDockerfileVersions(dockerfile, "1.96.0"), [
    { line: 2, found: "1-bookworm" },
  ]);
});

test("运行时的 debian 镜像不参与比较", () => {
  const dockerfile = "FROM rust:1.96.0-bookworm AS build\nFROM debian:bookworm-slim\n";
  assert.deepEqual(mismatchedDockerfileVersions(dockerfile, "1.96.0"), []);
});

// 多个阶段各自写错时两条都要报：只报一条会让人以为改一处就够
test("多个 Rust 阶段各自报行号", () => {
  const dockerfile = [
    "FROM rust:1.95.0-bookworm AS first",
    "FROM rust:stable AS second",
  ].join("\n");
  assert.deepEqual(mismatchedDockerfileVersions(dockerfile, "1.96.0"), [
    { line: 1, found: "1.95.0-bookworm" },
    { line: 2, found: "stable" },
  ]);
});
