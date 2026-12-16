import assert from 'node:assert/strict';
import fs from 'node:fs';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { execFileSync, execSync, spawn } from 'node:child_process';
import { loopback } from './回环更新源.mjs';
import { setTimeout as sleep } from 'node:timers/promises';
import { randomUUID } from 'node:crypto';
import { appBinaryPath } from './generate-updater-json.mjs';

const root = fileURLToPath(new URL('../', import.meta.url));
const historicalCommit = 'aacd78ceef1338868476ac31f1729f011333a5b7';
function versions(baseline) {
  assert.ok(['same', 'v0.2.4'].includes(baseline), '未知升级基线');
  return baseline === 'same' ? ['0.0.1', '0.0.2'] : ['0.2.4', '0.2.5'];
}
const read = file => fs.readFileSync(file, 'utf8');
const json = file => JSON.parse(read(file));

export function checkRunner(env, platform, os, arch) {
  assert.equal(env.GITHUB_ACTIONS, 'true', '只允许 GitHub Actions 托管机');
  assert.equal(env.RUNNER_ENVIRONMENT, 'github-hosted');
  assert.ok(env.RUNNER_TEMP && !env.TAURI_SIGNING_PRIVATE_KEY && !env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD);
  const key = { 'win32-x64': 'windows-x86_64', 'darwin-arm64': 'darwin-aarch64', 'darwin-x64': 'darwin-x86_64' }[os + '-' + arch];
  assert.ok(key && key === platform, '实际架构与矩阵不符');
}

export function validate(platform, pid, a, b, done, baseline = 'same') {
  const [before, after] = versions(baseline);
  if (baseline === 'v0.2.4') {
    assert.equal(a.legacy, true, '旧版未写入历史格式');
    assert.equal(b.legacy, true, '重启时没有读到旧版配置文件');
    assert.equal(a.policyVerified, true, '历史客户端未缓存验签通过的策略');
    for (const s of [a, b, done]) assert.equal(s.historicalTask, true, '历史任务字段丢失');
  }
  for (const s of [a, b, done]) {
    assert.equal(s.platform, platform);
    assert.equal(s.installed, true, '未从同一安装位置启动');
    assert.equal(s.tasks, 1);
    assert.match(s.digest, /^[a-f0-9]{64}$/);
    assert.equal(s.digest, a.digest, '任务配置变化');
    assert.ok(Number.isSafeInteger(s.at) && Number.isSafeInteger(s.next) && s.next > s.at);
  }
  assert.equal(a.pid, pid);
  assert.equal(a.version, before);
  assert.equal(a.state, 'staged');
  assert.equal(a.target, after);
  assert.equal(a.runs, 0);
  assert.ok(Number.isSafeInteger(b.pid) && b.pid > 0 && b.pid !== pid);
  assert.equal(b.version, after);
  assert.equal(b.runs, 0);
  assert.equal(b.next, a.next);
  assert.equal(done.pid, b.pid);
  assert.equal(done.version, after);
  assert.equal(done.runs, 1);
  assert.equal(done.scheduled, true);
  assert.ok(a.at <= b.at && done.at >= b.next && done.next > b.next);
}

// 只复制构建白名单。注入锚点若漂移立即失败，尤其不能回退到正式更新源。
export function prepare(dir, url, os = process.platform, history = null) {
  assert.match(url, /^http:\/\/127\.0\.0\.1:\d+\/updater\.json$/);
  assert.equal(fs.readdirSync(dir).length, 0);
  const files = ['src', 'public', 'index.html', 'package.json', 'package-lock.json', 'tsconfig.json', 'tsconfig.node.json',
    'vite.config.ts', 'CHANGELOG.md', 'rust-toolchain.toml', 'cloud/src',
    'scripts/check-release-notes.mjs', 'scripts/gen-changelog.mjs', 'scripts/sync-version.mjs',
    'scripts/generate-update-policy.mjs', 'scripts/generate-updater-json.mjs',
    ...['src', 'assets', 'icons', 'capabilities', 'build.rs', 'entitlements.plist', 'installer-hooks.nsh',
      'Cargo.toml', 'Cargo.lock', 'tauri.conf.json'].map(name => 'src-tauri/' + name)];
  if (history?.old) {
    // Windows 自带 tar 可能损坏 UTF-8 文件名。临时索引只读标签，按白名单导出到副本。
    const index = join(dir, '临时索引');
    const git = (args, input) => execFileSync('git', args, { cwd: root, input,
      env: { ...process.env, GIT_INDEX_FILE: index } });
    const commit = git(['rev-parse', '--verify', 'refs/tags/v0.2.4^{commit}']).toString().trim();
    assert.equal(commit, historicalCommit, 'v0.2.4 标签指向发生变化');
    git(['read-tree', commit]);
    const paths = git(['ls-files', '-z', '--error-unmatch', '--', ...files]);
    git(['checkout-index', '--prefix=' + dir.replaceAll('\\', '/') + '/', '-z', '--stdin'], paths);
    fs.unlinkSync(index);
    assert.equal(json(join(dir, 'src-tauri/tauri.conf.json')).version, '0.2.4');
    execFileSync(process.execPath, ['scripts/sync-version.mjs', '--check'], { cwd: dir });
  } else {
    for (const name of files) fs.cpSync(join(root, name), join(dir, name), { recursive: true });
  }
  const base = join(dir, 'src-tauri');
  const edit = (name, anchor, replacement) => {
    const file = join(base, name);
    const source = read(file);
    assert.equal(source.match(anchor)?.length, 1, '注入位置变化 ' + name);
    fs.writeFileSync(file, source.replace(anchor, () => replacement));
  };
  fs.copyFileSync(join(root, 'scripts/升级探针.rs'), join(base, 'src/升级探针.rs'));
  const driver = history?.old ? '历史升级操作.ts' : '升级操作.ts';
  fs.copyFileSync(join(root, 'scripts', driver), join(dir, 'src/升级操作.ts'));
  fs.appendFileSync(join(dir, 'src/main.tsx'), '\nimport "./升级操作";\n');
  edit('src/lib.rs', /pub mod diag;/g, 'pub mod diag;\n#[path = "升级探针.rs"] mod probe;');
  edit('src/lib.rs', /commands::get_config,/g, 'probe::p3_record, commands::get_config,');
  edit('src/lib.rs', /let report = migrate::migrate_data_dir[\s\S]*?migrate::remove_legacy_autostart\(\);/g, 'probe::seed(&data_dir);');
  edit('src/diag.rs', /pub\(crate\) fn endpoint_override\(\) -> Option<String> \{[\s\S]*?\n\}/g,
    'pub(crate) fn endpoint_override() -> Option<String> { Some("' + url + '".into()) }');
  // 避免 ad-hoc 签名更换后 macOS 弹钥匙串授权。仍经产品加密、原子写和解密路径。
  if (history) {
    edit('src/store.rs', /const APP_KEY: &\[u8; 16\] = b"[^"]+";/g,
      'const APP_KEY: &[u8; 16] = b"' + history.legacyKey + '";');
  }
  if (history?.old) {
    // v0.2.4 的 AccountResult 尚无回读详情，保持产品类型和序列化不变。
    edit('src/升级探针.rs', /        reading: None,\r?\n/g, '');
  } else {
    edit('src/store.rs', /fn local_key\(\) -> Option<\[u8; 32\]> \{[\s\S]*?\n\}/g,
      'fn local_key() -> Option<[u8; 32]> { Some(*b"' + randomUUID().replaceAll('-', '') + '") }');
  }
  // v0.2.4 是旧版循环（`let r = ...`），当前版一条任务只跑绑定账号（`let result = ...`）。
  if (history?.old) {
    edit('src/runner/mod.rs', /let r = run_account\(account, p, &mut tokens\);/g, 'let r = crate::probe::simulate(account);');
  } else {
    edit('src/runner/mod.rs', /let result = run_account\(account, p, &mut tokens\);/g, 'let result = crate::probe::simulate(account);');
  }
  if (os === 'darwin') {
    fs.copyFileSync(join(root, 'scripts/Mac验收.rs'), join(base, 'src/Mac验收.rs'));
    fs.copyFileSync(join(root, 'scripts/窗口截图.m'), join(base, '窗口截图.m'));
    edit('build.rs', /tauri_build::build\(\)/g, 'cc::Build::new().file("窗口截图.m").flag("-fobjc-arc").compile("snapshot");\n    tauri_build::build()');
    edit('Cargo.toml', /^\[build-dependencies\]/gm, '[build-dependencies]\ncc = "1"');
  } else {
    edit('Cargo.toml', /^\[target\.'cfg\(windows\)'\.dependencies\]/gm,
      '[target.\'cfg(windows)\'.dependencies]\nwebview2-com = "0.39"\nwindows = { version = "0.62", features = ["Win32_System_Com", "Win32_UI_Shell"] }');
  }
  const file = join(base, 'tauri.conf.json');
  const conf = json(file);
  conf.identifier = 'com.timerbox.p3.run' + (history?.id ?? randomUUID().replaceAll('-', ''));
  conf.productName = conf.bundle.publisher = 'TimerBoxP3';
  conf.mainBinaryName = 'timerbox-p3';
  conf.plugins.updater.endpoints = [url];
  conf.plugins.updater.dangerousInsecureTransportProtocol = true;
  fs.writeFileSync(file, JSON.stringify(conf, null, 2));
}

export function setVersion(dir, version, pubkey) {
  const file = join(dir, 'src-tauri/tauri.conf.json');
  const conf = json(file);
  conf.version = version;
  conf.plugins.updater.pubkey = pubkey;
  fs.writeFileSync(file, JSON.stringify(conf, null, 2));
  const cargo = join(dir, 'src-tauri/Cargo.toml');
  fs.writeFileSync(cargo, read(cargo).replace(/^version = ".*"/m, 'version = "' + version + '"'));
  execFileSync(process.execPath, ['scripts/sync-version.mjs'], { cwd: dir });
}

export function preparePair(dir, url, baseline, os = process.platform) {
  versions(baseline);
  if (baseline === 'same') {
    prepare(dir, url, os);
    return dir;
  }
  const history = { id: randomUUID().replaceAll('-', ''), legacyKey: randomUUID().replaceAll('-', '').slice(0, 16) };
  prepare(dir, url, os, history);
  const old = join(dir, 'v0.2.4');
  fs.mkdirSync(old);
  prepare(old, url, os, { ...history, old: true });
  return old;
}

function buildPair(dir, source, platform, stage, baseline) {
  const [before, after] = versions(baseline);
  const old = preparePair(dir, source.url, baseline);
  if (old !== dir) execSync('npm ci', { cwd: old, stdio: 'inherit' });
  fs.symlinkSync(join(root, 'node_modules'), join(dir, 'node_modules'), 'junction');
  const windows = process.platform === 'win32';
  const base = join(dir, 'src-tauri');
  const cli = join(dir, 'node_modules/@tauri-apps/cli/tauri.js');
  const key = join(dir, 'p3.key');
  const password = randomUUID();
  execFileSync(process.execPath, [cli, 'signer', 'generate', '--ci', '-p', password, '-w', key],
    { cwd: dir, stdio: 'ignore' });
  const pubkey = read(key + '.pub').trim();
  const env = { ...process.env, TAURI_SIGNING_PRIVATE_KEY: read(key).trim(),
    TAURI_SIGNING_PRIVATE_KEY_PASSWORD: password, TIMERBOX_CLOUD_ORIGIN: 'https://127.0.0.1:1',
    P3_RECORD_DIR: base, P3_BEFORE: before, CARGO_TARGET_DIR: join(base, 'target'),
    POLICY_OUTPUT: join(dir, 'dist/update-policy.json') };
  fs.unlinkSync(key);
  const node = (...args) => execFileSync(process.execPath, args, { cwd: dir, env, stdio: 'inherit' });
  const bundle = join(base, 'target/release/bundle', windows ? 'nsis' : 'macos');
  const app = join(dir, 'TimerBoxP3.app');
  for (const [version, cwd] of [[before, old], [after, dir]]) {
    stage('构建 ' + version);
    setVersion(cwd, version, pubkey);
    execFileSync(process.execPath, [join(cwd, 'node_modules/@tauri-apps/cli/tauri.js'),
      'build', '--ci', '--bundles', windows ? 'nsis' : 'app'], { cwd, env, stdio: 'inherit' });
    if (version === before) {
      // 清单生成器取目录中首个签名包。整目录移走，防止误把 A 签名配给 B。
      fs.renameSync(bundle, join(dir, 'old'));
    }
  }
  stage('生成验签清单与策略');
  node('scripts/generate-updater-json.mjs');
  node('scripts/generate-update-policy.mjs');
  const manifest = json(join(dir, 'dist/updater.json'));
  assert.equal(manifest.version, after);
  const entry = manifest.platforms[platform];
  const file = decodeURIComponent(new URL(entry.url).pathname.split('/').pop());
  source.serve(manifest, platform, fs.readFileSync(join(bundle, file)),
    fs.readFileSync(env.POLICY_OUTPUT), fs.readFileSync(env.POLICY_OUTPUT + '.sig'));

  stage('安装 ' + before);
  if (windows) {
    const target = join(dir, 'install');
    assert.doesNotMatch(target, /\s/, 'NSIS /D 目录不能含空格');
    const setup = fs.readdirSync(join(dir, 'old')).filter(f => f.endsWith('.exe'));
    assert.equal(setup.length, 1);
    execFileSync(join(dir, 'old', setup[0]), ['/S', '/D=' + target], { timeout: 120000 });
    return join(target, 'timerbox-p3.exe');
  }
  execFileSync('ditto', [join(dir, 'old/TimerBoxP3.app'), app]);
  return appBinaryPath(app);
}

export function completePng(bytes) {
  return bytes.length > 1024 && bytes.subarray(0, 8).toString('hex') === '89504e470d0a1a0a'
    && bytes.subarray(-8).toString('hex') === '49454e44ae426082';
}

export const windowSteps = ['visible', 'geometry', 'fullscreen', 'minimized', 'restored',
  'fullscreen-again', 'hidden', 'background', 'reopened'];

export function validateAgent(agent, exe) {
  assert.equal(agent.Label, 'TimerBoxP3');
  assert.equal(agent.RunAtLoad, true);
  assert.deepEqual(agent.ProgramArguments, [exe], '自启动路径未跟随应用移动');
}

async function checkMac(dir, pid, plist, stage) {
  const base = join(dir, 'src-tauri');
  for (const step of windowSteps) assert.equal(read(join(base, step + '.ok')), String(pid));
  // done.json 落盘时前端还没调用 quitApp，不能移动运行中的应用。
  for (let i = 0; i < 100; i++) {
    try { process.kill(pid, 0); } catch (e) {
      if (e.code === 'ESRCH') break;
      throw e;
    }
    await sleep(200);
    assert.ok(i < 99, '等待新版退出超时');
  }
  const app = join(dir, 'TimerBoxP3.app');
  const moved = join(dir, 'Moved App', 'TimerBoxP3.app');
  const checkAgent = bundle => {
    const data = execFileSync('/usr/bin/plutil', ['-convert', 'json', '-o', '-', plist], { encoding: 'utf8' });
    validateAgent(JSON.parse(data), fs.realpathSync(appBinaryPath(bundle)));
  };
  async function waitExit(child, exit, ms) {
    for (let i = 0; i < Math.ceil(ms / 150) && !exit.value; i++) await sleep(150);
  }
  function launch(bundle, name) {
    const child = spawn(appBinaryPath(bundle), [], { cwd: dir, stdio: 'ignore',
      env: { ...process.env, TIMERBOX_P3_CASE: name } });
    const exit = { value: null };
    child.on('exit', (code, signal) => { exit.value = { code, signal }; });
    child.on('error', error => { exit.value = { error }; });
    return (async () => {
      await waitExit(child, exit, 15000);
      if (!exit.value) {
        // 借鉴 cc-bridge：合成按键可能因应用未激活/菜单未就绪没递到。
        // 用 Apple Event quit（与 ⌘Q 同一条退出路径，不需辅助功能权限）区分「按键没递到」与「退出被拦截」。
        const info = join(bundle, 'Contents/Info.plist');
        const bundleId = execFileSync('/usr/libexec/PlistBuddy', ['-c', 'Print :CFBundleIdentifier', info],
          { encoding: 'utf8' }).trim();
        assert.match(bundleId, /^[A-Za-z0-9.-]+$/);
        try {
          execFileSync('osascript', ['-e', `tell application id "${bundleId}" to quit`],
            { timeout: 10000, stdio: 'ignore' });
        } catch {}
        await waitExit(child, exit, 15000);
        if (!exit.value) {
          child.kill('SIGKILL');
          throw Error('⌘Q 与 Apple Event 均未退出 ' + name);
        }
        stage('Apple Event quit 生效（合成 ⌘Q 未递到）');
      }
      assert.equal(exit.value.code, 0, '⌘Q 未正常退出 ' + name);
      assert.equal(read(join(base, name + '.ok')), String(child.pid));
      assert.ok(!fs.existsSync(join(base, 'failed.json')), '启动自检未通过 ' + name);
    })();
  }
  stage('核对自启动原路径');
  checkAgent(app);
  fs.mkdirSync(join(dir, 'Moved App'));
  fs.renameSync(app, moved);
  stage('移动应用后启动并验证 ⌘Q');
  await launch(moved, 'moved');
  checkAgent(moved);
  stage('关闭自启动并移回原位');
  await launch(moved, 'disable');
  assert.ok(!fs.existsSync(plist));
  fs.renameSync(moved, app);
  await launch(app, 'disabled');
  assert.ok(!fs.existsSync(plist));
  stage('移动后自启动与原生退出通过');
}

async function run(platform, baseline) {
  checkRunner(process.env, platform, process.platform, process.arch);
  versions(baseline);
  const plist = process.platform === 'darwin' && join(homedir(), 'Library/LaunchAgents/TimerBoxP3.plist');
  if (plist) assert.ok(!fs.existsSync(plist), '不覆盖已有登录项');
  const out = join(process.env.RUNNER_TEMP, 'p3-evidence');
  fs.mkdirSync(out);
  const dir = fs.mkdtempSync(join(process.env.RUNNER_TEMP, 'timerbox-p3-'));
  const base = join(dir, 'src-tauri');
  const result = { platform, baseline, commit: process.env.GITHUB_SHA,
    beforeCommit: baseline === 'same' ? process.env.GITHUB_SHA : historicalCommit, passed: false, events: [] };
  function stage(name) {
    result.events.push({ name, at: new Date().toISOString() });
    fs.writeFileSync(join(out, '验收.json'), JSON.stringify(result, null, 2));
    console.log('[P3]', name);
  }
  stage('准备临时副本');
  const source = await loopback();
  let child;
  try {
    const exe = buildPair(dir, source, platform, stage, baseline);
    fs.writeFileSync(join(base, 'exe.txt'), exe);
    stage('仅启动旧版');
    child = spawn(exe, [], { cwd: dir, stdio: 'ignore' });
    let launchError = false;
    child.on('error', () => { launchError = true; });
    const deadline = Date.now() + 260000;
    while (Date.now() < deadline) {
      await sleep(500);
      assert.ok(!launchError && !child.signalCode && !child.exitCode, '旧进程异常退出');
      for (const phase of ['start', 'before', 'after', 'done', 'failed']) {
        const file = join(base, phase + '.json');
        if (!result[phase] && fs.existsSync(file)) {
          result[phase] = json(file);
          stage(phase);
        }
      }
      if (result.failed) {
        await sleep(3000);
        throw Error('客户端验收失败');
      }
      if (plist && result.after) {
        result.windows ??= [];
        for (const step of windowSteps.slice(result.windows.length)) {
          const marker = join(base, step + '.ok');
          if (!fs.existsSync(marker) || read(marker) !== String(result.after.pid)) break;
          result.windows.push(step);
          stage('窗口 ' + step);
        }
      }
      if (result.done && child.exitCode === 0) {
        stage('核对进程、任务和调度');
        validate(platform, child.pid, result.before, result.after, result.done, baseline);
        stage('核对回环请求和截图');
        for (const url of ['/updater.json', '/update-policy.json', '/update-policy.json.sig',
          platform.startsWith('windows-') ? '/installer.exe' : '/update.app.tar.gz']) {
          assert.ok(source.hits.has(url), '未访问 ' + url);
        }
        for (const name of ['before.png', 'done.png']) assert.ok(completePng(fs.readFileSync(join(base, name))));
        if (plist) await checkMac(dir, result.after.pid, plist, stage);
        result.passed = true;
        stage('通过');
        return;
      }
    }
    throw Error('等待原位重启或定时任务超时');
  } finally {
    source.close();
    if (child?.pid && child.exitCode === null) child.kill();
    if (plist && fs.existsSync(plist)) fs.unlinkSync(plist);
    for (const name of ['before.png', 'done.png', 'failed.png']) {
      const file = join(base, name);
      if (fs.existsSync(file)) fs.copyFileSync(file, join(out, name));
    }
    // 只复制探针写入的受控阶段标记（pid/固定错误码），不复制配置、日志或路径。
    for (const name of ['moved.ok', 'disable.ok', 'disabled.ok',
      'relaunch-moved.txt', 'relaunch-disable.txt', 'relaunch-disabled.txt']) {
      const file = join(base, name);
      if (fs.existsSync(file)) fs.writeFileSync(join(out, name), read(file).slice(0, 120));
    }
    if (!result.passed) stage('未通过');
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await run(process.argv[2], process.argv[3] ?? 'same').catch(() => {
    // CLI 异常可能带命令参数和本机路径，上传内容只允许固定阶段、指标和窗口截图。
    console.error('P3 覆盖升级失败。仅限 GitHub 托管机，详见验收阶段记录。');
    // 像 cc-bridge 一样把受控的阶段与固定错误码直接打到 CI 日志，免得每次失败都要先下载 artifact。
    try {
      const out = join(process.env.RUNNER_TEMP ?? '', 'p3-evidence');
      const result = json(join(out, '验收.json'));
      const last = result.events.filter(e => e.name !== '未通过').at(-1)?.name ?? '';
      if (/^[\w \u4e00-\u9fff-]{1,40}$/.test(last)) console.error('最后阶段: ' + last);
      for (const name of ['relaunch-moved.txt', 'relaunch-disable.txt', 'relaunch-disabled.txt']) {
        const file = join(out, name);
        if (!fs.existsSync(file)) continue;
        const value = read(file).trim();
        if (/^[a-z-]{1,40}$/.test(value)) console.error(name + ': ' + value);
      }
    } catch {}
    process.exitCode = 1;
  });
}
