import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';
import { execFileSync } from 'node:child_process';
import { runInNewContext } from 'node:vm';
import ts from 'typescript';
import { parseJobs } from './workflow-wiring.mjs';
import { checkRunner, validate, prepare, preparePair, setVersion, validateAgent, windowSteps } from './覆盖升级.mjs';

const platform = 'windows-x86_64';
const env = { GITHUB_ACTIONS: 'true', RUNNER_ENVIRONMENT: 'github-hosted', RUNNER_TEMP: os.tmpdir() };

test('本机、自托管、架构不符或携带生产签名时，构建安装前拒绝', () => {
  checkRunner(env, platform, 'win32', 'x64');
  checkRunner(env, 'darwin-aarch64', 'darwin', 'arm64');
  checkRunner(env, 'darwin-x86_64', 'darwin', 'x64');
  for (const patch of [{ GITHUB_ACTIONS: '' }, { RUNNER_ENVIRONMENT: 'self-hosted' },
    { RUNNER_TEMP: '' }, { TAURI_SIGNING_PRIVATE_KEY: 'forbidden' }]) {
    assert.throws(() => checkRunner({ ...env, ...patch }, platform, 'win32', 'x64'));
  }
  assert.throws(() => checkRunner(env, 'darwin-x86_64', 'darwin', 'arm64'));
});

test('只有原位重启的签名目标版本、同一任务同一时刻、一次定时成功才通过', () => {
  const a = { version: '0.0.1', pid: 11, platform, tasks: 1, digest: 'a'.repeat(64),
    next: 200, at: 50, runs: 0, target: '0.0.2', state: 'staged', installed: true };
  const b = { ...a, version: '0.0.2', pid: 12, at: 110 };
  const done = { ...b, next: 86600, at: 202, runs: 1, scheduled: true };
  validate(platform, 11, a, b, done);
  for (const patch of [{ pid: 11 }, { version: '0.0.1' }, { tasks: 2 }, { digest: 'b'.repeat(64) },
    { next: null }, { next: 201 }, { at: 201 }, { runs: 1 }, { installed: false }, { platform: 'darwin-x86_64' }]) {
    assert.throws(() => validate(platform, 11, a, { ...b, ...patch }, done));
  }
  for (const patch of [{ pid: 13 }, { runs: 2 }, { scheduled: false }, { at: 199 }, { next: 200 }]) {
    assert.throws(() => validate(platform, 11, a, b, { ...done, ...patch }));
  }
  assert.throws(() => validate(platform, 10, a, b, done));
  assert.throws(() => validate(platform, 11, { ...a, state: 'available' }, b, done));
});

test('隔离副本使用独立身份、临时公钥和唯一回环源，安装实现沿用源码', t => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'p3-test-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const src = new URL('../src-tauri/', import.meta.url);
  const original = JSON.parse(fs.readFileSync(new URL('tauri.conf.json', src)));
  const url = 'http://127.0.0.1:42300/updater.json';
  prepare(dir, url);
  for (const version of ['0.0.1', '0.0.2']) {
    setVersion(dir, version, 'temporary');
    const conf = JSON.parse(fs.readFileSync(path.join(dir, 'src-tauri/tauri.conf.json')));
    assert.equal(conf.version, version);
    assert.notEqual(conf.identifier, original.identifier);
    assert.notEqual(conf.productName, original.productName);
    assert.equal(conf.plugins.updater.pubkey, 'temporary');
    assert.equal(conf.plugins.updater.requireSignedVersion, true);
    assert.deepEqual(conf.plugins.updater.endpoints, [url]);
    assert.equal(conf.plugins.updater.windows.installMode, 'passive');
  }
  assert.deepEqual(fs.readFileSync(path.join(dir, 'src-tauri/src/update/install.rs')),
    fs.readFileSync(new URL('src/update/install.rs', src)));
  for (const file of ['.keys', '.git', 'release-policy.json', 'src-tauri/target', 'dist']) {
    assert.equal(fs.existsSync(path.join(dir, file)), false);
  }
});

test('Mac 验收只注入隔离副本，必须走窗口事件、原生菜单和完整后台执行链', t => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'p3-mac-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  prepare(dir, 'http://127.0.0.1:42300/updater.json', 'darwin');
  const read = name => fs.readFileSync(path.join(dir, 'src-tauri', name), 'utf8');
  assert.equal(JSON.parse(read('tauri.conf.json')).productName, 'TimerBoxP3');
  assert.ok(read('build.rs').includes('窗口截图.m'));
  assert.ok(read('窗口截图.m').includes('performKeyEquivalent:key'));
  assert.ok(read('src/升级探针.rs').includes('mac::windows(&app).await?'));
  const code = read('src/Mac验收.rs');
  assert.deepEqual([...code.matchAll(/check\("([a-z-]+)"/g)].map(m => m[1]), windowSteps);
  assert.ok(code.includes('w.close()') && code.includes('window::ensure(app)'));
  assert.ok(code.includes('hidden() && run_log::load'));
  assert.equal(fs.existsSync(new URL('../src-tauri/src/Mac验收.rs', import.meta.url)), false);
});

test('移动后的 LaunchAgent 必须只指向新路径并启用登录启动', () => {
  const moved = '/Moved App/TimerBoxP3.app/Contents/MacOS/timerbox-p3';
  const agent = { Label: 'TimerBoxP3', RunAtLoad: true, ProgramArguments: [moved] };
  validateAgent(agent, moved);
  for (const patch of [{ Label: 'TimerBox' }, { RunAtLoad: false }, { ProgramArguments: [] },
    { ProgramArguments: [moved.replace('/Moved App', '')] }, { ProgramArguments: [moved, 'other'] }]) {
    assert.throws(() => validateAgent({ ...agent, ...patch }, moved));
  }
});

test('v0.2.4 标签副本保留旧更新器与任务存储，和新版共用隔离身份', t => {
  const url = 'http://127.0.0.1:42300/updater.json';
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'p3-history-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  assert.throws(() => preparePair(dir, url, 'unknown'));
  const old = preparePair(dir, url, 'v0.2.4', 'win32');
  const read = (base, file) => fs.readFileSync(path.join(base, file), 'utf8').replaceAll('\r\n', '\n');
  for (const file of ['src/UpdatePanel.tsx', 'src-tauri/src/update/install.rs', 'src-tauri/src/config/persist.rs',
    'src-tauri/src/scheduler/run.rs', 'src-tauri/assets/sites/签到候选.json', 'package-lock.json']) {
    assert.equal(read(old, file), execFileSync('git', ['show', 'v0.2.4:' + file], { encoding: 'utf8' }).replaceAll('\r\n', '\n'));
  }
  assert.notEqual(read(old, 'src-tauri/src/update/install.rs'), read(dir, 'src-tauri/src/update/install.rs'));
  const configs = [old, dir].map((base, index) => {
    const version = index ? '0.2.5' : '0.2.4';
    setVersion(base, version, 'temporary');
    const conf = JSON.parse(read(base, 'src-tauri/tauri.conf.json'));
    assert.equal(conf.version, version);
    assert.match(conf.identifier, /^com[.]timerbox[.]p3[.]run[a-f0-9]{32}$/);
    assert.deepEqual(conf.plugins.updater.endpoints, [url]);
    assert.equal(conf.plugins.updater.pubkey, 'temporary');
    assert.equal(conf.plugins.updater.requireSignedVersion, true);
    assert.ok(read(base, 'src-tauri/src/diag.rs').includes(url));
    assert.ok(read(base, 'src-tauri/src/runner/mod.rs').includes('crate::probe::simulate(account)'));
    return conf;
  });
  assert.equal(configs[0].identifier, configs[1].identifier);
  const key = base => read(base, 'src-tauri/src/store.rs').match(/const APP_KEY: .*b"([a-f0-9]{16})";/)[1];
  assert.equal(key(old), key(dir));
  assert.doesNotMatch(read(old, 'src-tauri/src/升级探针.rs'), /reading: None/);
  assert.match(read(dir, 'src-tauri/src/升级探针.rs'), /reading: None/);
  assert.match(read(old, 'src/升级操作.ts'), /下载更新/);
  assert.doesNotMatch(read(old, 'src/升级操作.ts'), /packageId|mandatory/);
  assert.match(read(dir, 'src/升级操作.ts'), /packageId/);
});

test('旧界面从可用版本进入手动下载，核对策略后才安装', async () => {
  const source = fs.readFileSync(new URL('./历史升级操作.ts', import.meta.url), 'utf8');
  const { outputText } = ts.transpileModule(source, {
    compilerOptions: { target: ts.ScriptTarget.ES2020, module: ts.ModuleKind.CommonJS },
  });
  async function exercise(policy) {
    const steps = [];
    let open = false, phase = 'available';
    class Button {
      constructor(label) { this.textContent = label; }
      getClientRects() { return [{}]; }
      click() {
        steps.push(this.textContent);
        if (open) phase = 'staged';
        open = true;
      }
    }
    const api = {
      getUpdateState: async () => ({ phase, info: { currentVersion: '0.2.4', version: '0.2.5' } }),
      getUpdatePolicy: async () => { steps.push('策略'); return policy; },
      quitApp: async () => steps.push('退出'),
    };
    const document = {
      querySelector: selector => selector === 'button.update-badge' && new Button('打开'),
      querySelectorAll: selector => open && selector === '.update-card button'
        ? [new Button(phase === 'available' ? '下载更新' : '安装并重启')] : [],
    };
    const invoke = async (_, { phase }) => steps.push(phase);
    runInNewContext(outputText, { exports: {}, require: () => ({ invoke, api }), document,
      HTMLButtonElement: Button, setTimeout: fn => fn() });
    await new Promise(resolve => setImmediate(resolve));
    return steps;
  }
  assert.deepEqual(await exercise(null), ['start', '打开', '下载更新', '策略', 'before', '安装并重启']);
  assert.deepEqual(await exercise({ min: '0.2.5' }), ['start', '打开', '下载更新', '策略', 'failed', '退出']);
});

test('历史升级拒绝同源冒充、配置遗失、重启改期、漏跑和重复执行', () => {
  const a = { version: '0.2.4', pid: 11, platform, tasks: 1, digest: 'a'.repeat(64), legacy: true,
    historicalTask: true, policyVerified: true, next: 200, at: 50, runs: 0, target: '0.2.5', state: 'staged', installed: true };
  const b = { ...a, version: '0.2.5', pid: 12, at: 110 };
  const done = { ...b, next: 86600, at: 202, runs: 1, scheduled: true };
  const check = (x, y, z) => validate(platform, 11, x, y, z, 'v0.2.4');
  check(a, b, done);
  for (const patch of [{ version: '0.0.1' }, { legacy: false }, { policyVerified: false }]) {
    assert.throws(() => check({ ...a, ...patch }, b, done));
  }
  for (const patch of [{ pid: 11 }, { legacy: false }, { historicalTask: false }, { next: 201 }, { digest: 'b'.repeat(64) }]) {
    assert.throws(() => check(a, { ...b, ...patch }, done));
  }
  for (const patch of [{ runs: 0 }, { runs: 2 }, { scheduled: false }, { next: 200 }]) {
    assert.throws(() => check(a, b, { ...done, ...patch }));
  }
});

test('两条基线的三个托管机结果都卡发布，保留失败证据，不向演练提供生产密钥', () => {
  const workflow = fs.readFileSync(new URL('../.github/workflows/build.yml', import.meta.url), 'utf8');
  const jobs = parseJobs(workflow);
  assert.ok(jobs.publish.needs.includes('upgrade'));
  for (const job of ['preflight', 'publish']) {
    const section = workflow.split('  ' + job + ':')[1].split(/^  [\w-]+:/m)[0];
    assert.match(section, /if: github.event_name == 'push' && startsWith\(github.ref, 'refs\/tags\/v'\)/);
  }
  const block = workflow.split(/^  upgrade:/m)[1].split(/^  [\w-]+:/m)[0];
  for (const key of [platform, 'darwin-aarch64', 'darwin-x86_64']) assert.ok(block.includes(key));
  assert.match(block, /node scripts\/覆盖升级\.mjs/);
  assert.match(block, /workflow_dispatch/);
  assert.ok(block.includes('baseline: [same, v0.2.4]'));
  assert.ok(block.includes('platform: [windows-x86_64, darwin-aarch64, darwin-x86_64]'));
  assert.ok(block.includes('覆盖升级.mjs ${{ matrix.platform }} ${{ matrix.baseline }}'));
  assert.ok(block.includes('name: upgrade-${{ matrix.baseline }}-${{ matrix.platform }}'));
  assert.match(block, /fetch-depth: 0/);
  assert.match(block, /refs\/tags\/v/);
  assert.match(block, /if: always\(\)/);
  assert.match(block, /if-no-files-found: error/);
  assert.doesNotMatch(block, /continue-on-error|secrets\.|self-hosted/);
});

test('回环只提供当前架构、原签名、策略和目标包，兼容正式版回环与续传', async t => {
  const { loopback } = await import('./回环更新源.mjs');
  const server = await loopback();
  t.after(() => server.close());
  const manifest = { version: '0.0.2', platforms: {
    [platform]: { signature: 'win' }, 'darwin-aarch64': { signature: 'mac' },
  } };
  const get = path => fetch(new URL(path, server.url));
  assert.equal((await get('/updater.json')).status, 404);
  server.serve(manifest, 'darwin-aarch64', Buffer.from('abcdef'), Buffer.from('{}'), Buffer.from('sig'));
  const response = await (await get('/updater.json')).json();
  assert.deepEqual(Object.keys(response.platforms), ['darwin-aarch64']);
  const entry = response.platforms['darwin-aarch64'];
  assert.equal(entry.signature, 'mac');
  assert.equal(new URL(entry.url).origin, new URL(server.url).origin);
  const partial = await fetch(entry.url, { headers: { Range: 'bytes=2-' } });
  assert.equal(partial.status, 206);
  assert.equal(partial.headers.get('content-range'), 'bytes 2-5/6');
  assert.equal(await partial.text(), 'cdef');
  assert.equal((await fetch(entry.url, { headers: { Range: 'bytes=6-' } })).status, 416);
  assert.equal(await (await get('/update-policy.json.sig')).text(), 'sig');
  assert.equal(await (await get('/update-policy.json')).text(), '{}');
  assert.equal((await get('/installer.exe')).status, 404);
  assert.equal((await get('/p3.key')).status, 404);
  assert.equal(server.hits.size, 4);
  const smoke = await loopback();
  t.after(() => smoke.close());
  smoke.serve(manifest, platform, Buffer.from('setup'));
  const win = (await (await fetch(smoke.url)).json()).platforms[platform];
  assert.equal(win.signature, 'win');
  assert.equal(await (await fetch(win.url)).text(), 'setup');
});

test('空文件、截断截图和伪装文本均不计入证据', async () => {
  const { completePng } = await import('./覆盖升级.mjs');
  const png = fs.readFileSync(new URL('../src-tauri/icons/128x128.png', import.meta.url));
  assert.ok(completePng(png));
  for (const bytes of [Buffer.alloc(0), png.subarray(0, -5), Buffer.alloc(2048)]) {
    assert.equal(completePng(bytes), false);
  }
});
