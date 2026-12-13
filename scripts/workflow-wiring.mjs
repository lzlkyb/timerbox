#!/usr/bin/env node
// 工作流接线守卫：`build.yml` 里「job A 产出 → job B 消费」的每个字段都要真的连着。
//
// 为什么需要它：这个仓库已经踩过一次。`e2e-scope` 有一个 `run` 输出、`e2e` 有
// 五处 `needs.e2e-scope.outputs.run` 判断，看起来严丝合缝 —— 但 job 上少了
// 三行 `outputs:` 声明。结果 `needs.e2e-scope.outputs.run` 永远是空串，
// `== 'true'` 恒为假，端到端在「改动确实碰了签到运行时」的那次被静默跳过，
// CI 显示全绿。**假绿比红贵**：它不会叫，只会让门禁悄悄消失。
//
// 这里不校验语义对不对（那要跑起来才知道），只校验**接线通不通**：
//   1. 被 `needs` 引用的 job 必须存在；
//   2. `needs.<job>.outputs.<name>` 里每个 `<job>` 都必须在对方的 `needs` 里，
//      且对方必须在 job 级 `outputs:` 里声明过 `<name>`；
//   3. 声明了 `outputs:` 就必须有 step 真的写它（step id 对上号），
//      否则那个输出恒定为空 —— 和没声明只差一个更隐蔽。
//
// 用法：
//   node scripts/workflow-wiring.mjs                 # 检查默认工作流
//   node scripts/workflow-wiring.mjs --file <path>   # 检查指定文件

import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const DEFAULT_WORKFLOW = path.join(root, ".github", "workflows", "build.yml");

/** 该行的缩进（空格数）。Tab 在 YAML 里非法，这里不处理。 */
function indentOf(line) {
  return line.length - line.trimStart().length;
}

/** 去掉行尾注释（只处理 ` #` 开头那种，避免误伤值里的 `#`）。 */
function stripComment(line) {
  const i = line.search(/\s#/);
  return i >= 0 ? line.slice(0, i) : line;
}

/**
 * 极简 YAML 结构提取：只认 `jobs:` 下的两级结构，不引依赖。
 *
 * 返回 `{ [jobName]: { needs: string[], outputs: string[], stepIds: string[], stepRefs: object[] } }`。
 * 看起来像手写解析器，但工作流文件是我们自己维护的固定形状 —— 引入 yaml 库
 * 只为了读这一种结构不划算，而且它会在 CI 里多装一个包。
 */
export function parseJobs(text) {
  const lines = text.split(/\r?\n/);
  const jobs = {};
  let inJobs = false;
  let jobsIndent = -1;
  let current = null;
  let jobIndent = -1;
  /** 处在哪个区块：`needs` / `outputs` / `steps` / 其它。 */
  let section = null;
  let sectionIndent = -1;

  for (const raw of lines) {
    if (!raw.trim() || raw.trimStart().startsWith("#")) continue;
    const line = stripComment(raw);
    const indent = indentOf(line);
    const trimmed = line.trim();

    if (!inJobs) {
      if (/^jobs:\s*$/.test(trimmed) && indent === 0) {
        inJobs = true;
        jobsIndent = indent;
      }
      continue;
    }

    // 顶层（`jobs:` 同级）出现别的东西 = jobs 区结束
    if (indent <= jobsIndent) {
      if (trimmed !== "" && !/^\s/.test(raw)) {
        inJobs = false;
        current = null;
      }
      continue;
    }

    // 第一层：job 名（`  name:`）
    if (indent > jobsIndent && (jobIndent < 0 || indent <= jobIndent)) {
      const m = /^([A-Za-z0-9_-]+):\s*$/.exec(trimmed);
      if (m) {
        jobIndent = indent;
        current = m[1];
        jobs[current] = { needs: [], outputs: [], stepIds: [], stepRefs: [] };
        section = null;
        sectionIndent = -1;
        continue;
      }
    }

    if (!current) continue;

    // `needs: [a, b]` 或 `needs: a`
    const inlineNeeds = /^needs:\s*\[(.*)\]\s*$/.exec(trimmed);
    if (inlineNeeds) {
      jobs[current].needs = inlineNeeds[1]
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean);
      section = null;
      continue;
    }
    const singleNeeds = /^needs:\s*([A-Za-z0-9_-]+)\s*$/.exec(trimmed);
    if (singleNeeds) {
      jobs[current].needs = [singleNeeds[1]];
      section = null;
      continue;
    }
    if (/^needs:\s*$/.test(trimmed)) {
      section = "needs";
      sectionIndent = indent;
      continue;
    }

    if (/^outputs:\s*$/.test(trimmed)) {
      section = "outputs";
      sectionIndent = indent;
      continue;
    }
    if (/^steps:\s*$/.test(trimmed)) {
      section = "steps";
      sectionIndent = indent;
      continue;
    }
    // 其它顶层键（runs-on / name / timeout-minutes / if ...）结束当前区块
    if (indent === jobIndent + 2 && /^[A-Za-z0-9_-]+:/.test(trimmed)) {
      section = null;
      sectionIndent = -1;
      continue;
    }

    if (section === "needs" && indent > sectionIndent) {
      const m = /^-\s*([A-Za-z0-9_-]+)\s*$/.exec(trimmed);
      if (m) jobs[current].needs.push(m[1]);
      continue;
    }
    if (section === "outputs" && indent > sectionIndent) {
      const m = /^([A-Za-z0-9_-]+):\s*(.*)$/.exec(trimmed);
      if (m) {
        jobs[current].outputs.push(m[1]);
        const ref = /\$\{\{\s*steps\.([A-Za-z0-9_-]+)\.outputs\.([A-Za-z0-9_-]+)/.exec(m[2]);
        if (ref) jobs[current].stepRefs.push({ step: ref[1], output: ref[2] });
      }
      continue;
    }
    if (section === "steps") {
      // 找 `id: xxx`。两种写法都要认：
      //   - id: scope          （id 是 step 的第一个键）
      //   - name: xxx / id: y  （id 在后面几行）
      const bare = trimmed.replace(/^-\s+/, "");
      const m = /^id:\s*([A-Za-z0-9_-]+)\s*$/.exec(bare);
      if (m) jobs[current].stepIds.push(m[1]);
    }
  }

  // needs 也可能写成缩进列表，上面已覆盖；去重
  for (const job of Object.values(jobs)) {
    job.needs = [...new Set(job.needs)];
    job.outputs = [...new Set(job.outputs)];
    job.stepIds = [...new Set(job.stepIds)];
    job.stepRefs = job.stepRefs.filter(
      (ref, i, all) =>
        all.findIndex((other) => other.step === ref.step && other.output === ref.output) === i,
    );
  }
  return jobs;
}

/** 抽 `needs.<job>.outputs.<name>` 的全部引用。 */
export function outputRefs(text) {
  const refs = [];
  const re = /needs\.([A-Za-z0-9_-]+)\.outputs\.([A-Za-z0-9_-]+)/g;
  for (const m of text.matchAll(re)) {
    refs.push({ job: m[1], name: m[2] });
  }
  return refs;
}

/**
 * 检查接线。返回问题列表（空数组 = 全通）。
 *
 * 只看 `needs` 关系，不看条件写成什么样 —— 条件对不对要靠跑，接线通不通
 * 可以静态确定。
 */
export function checkWiring(text) {
  const jobs = parseJobs(text);
  const problems = [];

  // 1) needs 指向的 job 必须存在
  for (const [name, job] of Object.entries(jobs)) {
    for (const need of job.needs) {
      if (!(need in jobs)) {
        problems.push(`${name}: needs 指向不存在的 job "${need}"`);
      }
    }
  }

  // 2) 每个 output 引用都要有着落
  for (const [name, job] of Object.entries(jobs)) {
    for (const ref of job.stepRefs) {
      if (job.stepIds.length > 0 && !job.stepIds.includes(ref.step)) {
        problems.push(`${name}: outputs 引用了不存在的 step "${ref.step}"`);
      }
    }
  }
  const seen = new Set();
  for (const ref of outputRefs(text)) {
    const key = `${ref.job}.${ref.name}`;
    if (seen.has(key)) continue;
    seen.add(key);

    const source = jobs[ref.job];
    if (!source) {
      problems.push(`引用了不存在的 job "${ref.job}" 的输出 "${ref.name}"`);
      continue;
    }
    if (!source.outputs.includes(ref.name)) {
      problems.push(
        `${ref.job}: 被引用输出 "${ref.name}"，但 job 上没有声明 ` +
          `outputs.${ref.name} —— needs.${ref.job}.outputs.${ref.name} 会恒为空`,
      );
      continue;
    }
    // 3) 声明了就要有 step 真写它（写进 $GITHUB_OUTPUT 的那一步）
    if (source.stepIds.length === 0) {
      problems.push(`${ref.job}: 声明了输出 "${ref.name}"，但没有任何带 id 的 step`);
    }
  }

  // 4) 读了别人的输出，却没在 needs 里依赖对方 —— 真实运行里同样是空值。
  //    job 自己 `outputs:` 里那行 `${{ steps.x.outputs.y }}` 不算（它读的是 step，
  //    不是别的 job），按「这一行属于哪个 job」逐行归属。
  const lines = text.split(/\r?\n/);
  const owner = new Array(lines.length).fill(null);
  {
    let cur = null;
    let jobIndent = -1;
    for (let i = 0; i < lines.length; i += 1) {
      const line = lines[i];
      if (!line.trim() || line.trimStart().startsWith("#")) {
        owner[i] = cur;
        continue;
      }
      const indent = indentOf(line);
      const m = /^([A-Za-z0-9_-]+):\s*$/.exec(stripComment(line).trim());
      if (m && (jobIndent < 0 || indent <= jobIndent) && indent > 0) {
        cur = m[1];
        jobIndent = indent;
      }
      owner[i] = cur;
    }
  }
  for (let i = 0; i < lines.length; i += 1) {
    const self = owner[i];
    if (!self || !(self in jobs)) continue;
    for (const m of lines[i].matchAll(/needs\.([A-Za-z0-9_-]+)\.outputs\./g)) {
      const dep = m[1];
      // 这行如果是 `run: ${{ steps.scope.outputs.run }}` 这种（step 输出），
      // 正则已经排除了；剩下的是真的读别的 job。
      if (dep === self) continue;
      if (!jobs[self].needs.includes(dep)) {
        const msg = `${self}: 读了 ${dep} 的输出，但 needs 里没有 ${dep}`;
        if (!problems.includes(msg)) problems.push(msg);
      }
    }
  }

  return problems;
}

function argValue(argv, name) {
  const eq = argv.find((a) => a.startsWith(`--${name}=`));
  if (eq) return eq.slice(name.length + 3);
  const i = argv.indexOf(`--${name}`);
  if (i >= 0 && i + 1 < argv.length && !argv[i + 1].startsWith("--")) return argv[i + 1];
  return undefined;
}

function main(argv) {
  const file = argValue(argv, "file") ?? DEFAULT_WORKFLOW;
  const text = readFileSync(file, "utf8");
  const problems = checkWiring(text);
  if (problems.length === 0) {
    console.log(`✅ ${path.relative(root, file)} 的 job 接线完整`);
    return 0;
  }
  console.error(`❌ ${path.relative(root, file)} 有 ${problems.length} 处接线断裂：`);
  for (const p of problems) console.error(`  · ${p}`);
  return 1;
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  process.exit(main(process.argv.slice(2)));
}
