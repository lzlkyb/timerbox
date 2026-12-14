import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseJobs, outputRefs, checkWiring } from "./workflow-wiring.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const realWorkflow = readFileSync(
  path.join(root, ".github", "workflows", "build.yml"),
  "utf8",
);

/** 拼一份最小工作流：`outputs` 传 null 表示不声明。 */
function workflow({ outputs = true, needs = true } = {}) {
  return [
    "name: t",
    "on: push",
    "jobs:",
    "  scope:",
    "    runs-on: ubuntu-latest",
    ...(outputs ? ["    outputs:", "      run: ${{ steps.scope.outputs.run }}"] : []),
    "    steps:",
    "      - id: scope",
    "        run: echo hi",
    "  use:",
    ...(needs ? ["    needs: scope"] : []),
    "    runs-on: ubuntu-latest",
    "    steps:",
    "      - run: echo ${{ needs.scope.outputs.run }}",
    "",
  ].join("\n");
}

test("接线完整时没有意见", () => {
  assert.deepEqual(checkWiring(workflow()), []);
});

test("job 少了 outputs 声明：必须报出来", () => {
  // 这就是 2026-12-13 真实踩到的那个：run 有产出、使用方也读了，
  // 但 job 上没有 `outputs:` —— 表达式恒为空，端到端被静默跳过。
  const problems = checkWiring(workflow({ outputs: false }));
  assert.equal(problems.length, 1, problems.join("\n"));
  assert.match(problems[0], /e2e-scope|scope/);
  assert.match(problems[0], /恒为空/);
});

test("读了别人的输出却没写 needs：必须报出来", () => {
  const problems = checkWiring(workflow({ needs: false }));
  assert.equal(problems.length, 1, problems.join("\n"));
  assert.match(problems[0], /needs 里没有/);
});

test("needs 指向不存在的 job：必须报出来", () => {
  const text = [
    "jobs:",
    "  a:",
    "    needs: ghost",
    "    runs-on: ubuntu-latest",
    "    steps:",
    "      - run: echo a",
    "",
  ].join("\n");
  const problems = checkWiring(text);
  assert.equal(problems.length, 1);
  assert.match(problems[0], /ghost/);
});

test("outputs 声明了但没有任何带 id 的 step：必须报出来", () => {
  const text = [
    "jobs:",
    "  scope:",
    "    runs-on: ubuntu-latest",
    "    outputs:",
    "      run: ${{ steps.scope.outputs.run }}",
    "    steps:",
    "      - run: echo hi",
    "  use:",
    "    needs: scope",
    "    runs-on: ubuntu-latest",
    "    steps:",
    "      - run: echo ${{ needs.scope.outputs.run }}",
    "",
  ].join("\n");
  const problems = checkWiring(text);
  assert.equal(problems.length, 1, problems.join("\n"));
  assert.match(problems[0], /没有任何带 id 的 step/);
});

test("job output 引用不存在的 step id：必须报出来", () => {
  const text = workflow().replace(
    "steps.scope.outputs.run",
    "steps.missing.outputs.run",
  );
  const problems = checkWiring(text);
  assert.equal(problems.length, 1, problems.join("\n"));
  assert.match(problems[0], /不存在的 step/);
  assert.match(problems[0], /missing/);
});

test("声明 outputs 的那行表达式不算「读了别的 job」", () => {
  // `${{ steps.scope.outputs.run }}` 读的是 step，不该触发 needs 校验
  const jobs = parseJobs(workflow());
  assert.deepEqual(jobs.scope.outputs, ["run"]);
  assert.deepEqual(jobs.scope.stepIds, ["scope"]);
  assert.deepEqual(jobs.use.needs, ["scope"]);
  // 用 job 自身名字做前缀的输出引用不该被误判
  assert.deepEqual(outputRefs(workflow()), [{ job: "scope", name: "run" }]);
});

test("真实工作流必须接线完整", () => {
  // 这条是总闸：以后谁在 build.yml 里加 job 时漏了 outputs，这里先红。
  const problems = checkWiring(realWorkflow);
  assert.deepEqual(problems, [], problems.join("\n"));
});

test("真实工作流里 e2e 确实读了 e2e-scope 的输出", () => {
  // 反向确认：如果哪天有人删掉这些 if，端到端就成了无条件跑，
  // 这条会红 —— 提醒「路径过滤被摘掉了」而不是「守卫坏了」。
  const refs = outputRefs(realWorkflow).filter((r) => r.job === "e2e-scope");
  assert.ok(refs.length >= 1, "e2e 应该读 e2e-scope.run");
  assert.deepEqual([...new Set(refs.map((r) => r.name))], ["run"]);
});

test("真实工作流的 publish 等待 e2e 与云端门禁", () => {
  // 端到端按范围跳过时 job 仍保持 success，发布仍要等 e2e 与云端门禁。
  const jobs = parseJobs(realWorkflow);
  assert.ok(jobs.publish, "publish job 不见了");
  assert.ok(jobs.publish.needs.includes("e2e"), "publish 丢了 e2e 依赖");
  assert.ok(jobs.publish.needs.includes("cloud"), "publish 丢了 cloud 依赖");
  assert.ok(jobs.e2e, "e2e job 不见了");
  assert.ok(jobs.e2e.needs.includes("e2e-scope"), "e2e 没接上 e2e-scope");
});


// publish-gitee.mjs 的 --push 才需要 npm 依赖（undici 放宽上传超时），
// 而 publish job 只生成清单、从不 npm ci。0.2.3 因为把 undici 写成静态
// import，publish 在 ERR_MODULE_NOT_FOUND 上直接死，发版卡在最后一步。
// 这条守卫钉住分工：只用清单的 job 不许有 npm ci，会 --push 的必须有。
test("publish 不装依赖、gitee-mirror 装依赖：写反了任一边都会挂", () => {
  const jobBlock = (name) => {
    const re = new RegExp("^  " + name + ":\s*$", "m");
    const start = realWorkflow.search(re);
    assert.notEqual(start, -1, "找不到 job " + name);
    const rest = realWorkflow.slice(start + 1);
    const next = rest.search(/^  [a-zA-Z0-9_-]+:\s*$/m);
    return next === -1 ? rest : rest.slice(0, next);
  };
  const publish = jobBlock("publish");
  const mirror = jobBlock("gitee-mirror");

  assert.ok(
    !publish.includes("npm ci"),
    "publish 不该 npm ci：它只生成清单，install 一次要多等一分多钟",
  );
  assert.ok(
    mirror.includes("npm ci"),
    "gitee-mirror 必须 npm ci：--push 要动态 import undici",
  );
});
