// node --test cloud/tests/web_motion.mjs · 使用仓库的 playwright-core 和本机浏览器，所有请求均在本地拦截。
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { test } from 'node:test';
import { chromium } from 'playwright-core';

const read = (path) => readFileSync(new URL('../' + path, import.meta.url), 'utf8');
// 复用实际页面外壳与样式。看板数据走模拟接口，跳过服务端无脚本降级表格。
function pageHtml(name) {
  const source = read('templates/' + name + '.html');
  return read('templates/base.html')
    .replace(/{% block (\w+) %}.*?{% endblock %}/gs, (_, key) =>
      source.split('{% block ' + key + ' %}')[1]?.split('{% endblock %}')[0] || '')
    .replace(/{% include "([\w.]+)" %}/g, (_, file) => read('templates/' + file))
    .replace(/<main id="summary">.*?<\/main>/s, '<main id="summary"></main>')
    .replace('{% for t in tenants %}', '')
    .replaceAll('{{ t.email }}', 'demo@example.com')
    .replaceAll('{{ email }}', 'demo@example.com')
    .replace(/{% for .*?{% endfor %}/gs, '')
    .replace(/{%.*?%}|{{.*?}}/g, '');
}
const task = {
  name: '演示签到', device: 1, device_name: '电脑', account: 'demo', task: 'check', site: 'ModelScope',
  enabled: true, online: true, executor: 'local', times: ['09:30'], weekdays: [0, 1, 2, 3, 4, 5, 6],
};
const workspace = {
  email: 'demo@example.com', commands: [], jobs: [], creds: [], devices: [{ id: 1, name: '电脑', online: true }],
  bindings: { online: 1 }, tasks: [task, { ...task, name: '演示云端', executor: 'cloud', bound: true, task: 'daily' }],
  runs: ['ok', 'error'].map((status, i) => ({
    ...task, status, id: String(i), outcome: i ? '失败' : '成功',
    created_at: Math.floor(Date.now() / 1000) - 60 * i,
  })),
};

test('Web 云端控制台动效与交互', async (t) => {
  const channel = process.env.CHANNEL || (process.platform === 'win32' ? 'msedge' : 'chrome');
  const browser = await chromium.launch({ channel });
  t.after(() => browser.close());
  const page = await browser.newPage({ viewport: { width: 1180, height: 740 }, reducedMotion: 'no-preference' });
  page.setDefaultTimeout(4500);
  const errors = [];
  let polled = false;
  page.on('pageerror', (e) => errors.push(e.message));
  await page.route('**/*', (route) => {
    const path = new URL(route.request().url()).pathname;
    if (path === '/favicon.svg') return route.fulfill({ contentType: 'image/svg+xml', body: read('assets/timerbox.svg') });
    if (path === '/web/workspace') return route.fulfill({ json: workspace });
    if (path === '/web/notices') return route.fulfill({ json: { notices: [] } });
    if (path === '/web/trigger') return route.fulfill({ json: { kind: 'device', status: 'queued', command_id: 'test' } });
    if (path === '/web/commands/test') {
      const json = polled ? { status: 'done', status_label: '已完成' } : { status: 'pending', status_label: '排队中' };
      polled = true;
      return route.fulfill({ json });
    }
    if (path.startsWith('/assets/') || path.endsWith('.js')) {
      const asset = path.replace(/^\/(assets\/)?/, '');
      return route.fulfill({ path: fileURLToPath(new URL('../assets/' + asset, import.meta.url)) });
    }
    if (route.request().isNavigationRequest())
      return route.fulfill({ contentType: 'text/html', body: pageHtml(path.slice(1) || 'dashboard') });
    return route.abort();
  });
  const open = (path) => page.goto('http://timerbox.test/' + path);
  const click = (selector) => page.locator(selector).click();
  const action = (name) => click('[data-do="' + name + '"]');
  const act = (name) => click('[data-act="' + name + '"]');
  const close = () => page.keyboard.press('Escape');
  const still = () => page.evaluate(() => {
    return [document.getAnimations().length, document.querySelectorAll('.tv-yue canvas').length];
  });
  await open('');
  await page.waitForSelector('.task-row .identity');
  await page.waitForSelector('.tv-yue canvas');
  const pet = await page.locator('.tv-yue').elementHandle();
  const duration = await page.evaluate(() => {
    const tab = document.querySelector('[data-do="tab:2"]');
    document.querySelector('[data-do="tab:1"]').click();
    tab.click();
    return document.querySelector('#results').getAnimations().map((a) => a.effect.getTiming().duration);
  });
  assert.deepEqual(duration, [180]);
  assert.equal(await pet.evaluate((el) => el.isConnected), true);
  assert.equal(await page.locator('button.identity').count(), 1);
  await page.fill('.searchbar input', '不存在');
  await action('clear');
  assert.equal(await page.locator('button.identity').count(), 2);
  await act('agenda');
  assert.equal(await page.locator('dialog[open]').evaluate((el) => getComputedStyle(el).transitionDuration), '0.2s');
  await act('nextDay');
  await close();
  await page.waitForSelector('[data-act="agenda"]:focus');
  assert.equal(await page.locator('.tv-valley dialog').evaluate((el) => getComputedStyle(el).transitionDuration), '0.14s');
  await action('confirm:0');
  assert.equal(await page.locator('#drawer [data-yue]').getAttribute('data-yue'), 'wait-confirm');
  await action('submit:0');
  await page.waitForSelector('#progress[data-status="pending"]');
  assert.equal(await page.locator('#drawer [data-yue]').getAttribute('data-yue'), 'wait-confirm');
  await page.waitForSelector('#progress[data-status="done"]');
  await page.waitForSelector('#drawer canvas[data-clip="celebrate"]');
  assert.equal(await page.locator('canvas').count(), 1);
  await close();
  await click('.identity[data-do="task:1"]');
  await action('edit:1');
  await click('#add-time');
  assert.equal(await page.evaluate(() => document.activeElement.dataset.slot), '1');
  await click('[data-remove="1"]');
  assert.equal(await page.evaluate(() => document.activeElement.id), 'add-time');
  await click('[data-week="2"]');
  assert.equal(await page.evaluate(() => document.activeElement.dataset.week), '2');
  await close();
  await click('.rail a[href="/#logs"]');
  await action('range:1');
  assert.equal(await page.locator('.bars button').count(), 30);
  await action('receipt:1');
  await page.waitForSelector('#drawer canvas[data-clip="concerned"]');
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.waitForSelector('html[data-still]');
  await close();
  await action('tab:1');
  assert.deepEqual(await still(), [0, 0]);
  await page.emulateMedia({ reducedMotion: 'no-preference' });
  await click('.rail-nav a[href="/"]');
  await act('replay');
  await act('play');
  await page.waitForSelector('.tv-review canvas');
  await action('tab:2');
  assert.equal(await page.getAttribute('[data-act="play"]', 'title'), '暂停回放');
  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, value: true });
    document.dispatchEvent(new Event('visibilitychange'));
  });
  assert.deepEqual(await still(), [0, 0]);
  assert.equal(await page.getAttribute('[data-act="play"]', 'title'), '播放回放');
  await page.evaluate(() => {
    delete document.hidden;
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await page.waitForSelector('.tv-review canvas');
  await open('account');
  await click('#motion');
  await click('.pref-tabs a[href="#security"]');
  await page.waitForSelector('[data-page="security"]');
  assert.deepEqual(await still(), [0, 0]);
  await open('');
  await act('agenda');
  assert.deepEqual(await still(), [0, 0]);
  await close();
  await page.evaluate(() => {
    localStorage.removeItem('tb.motion');
    window.dispatchEvent(new Event('storage'));
  });
  await page.waitForSelector('.tv-yue canvas');
  await click('.rail a[href="/#accounts"]');
  await action('tab:1');
  await page.waitForSelector('#results .blank');
  await action('clear');
  await page.waitForSelector('#results [data-do="account:0"]');
  // 同任务换绑，旧账号的金额只保留在执行日志。重名时以执行时的绑定为准。
  const receipt = { ...workspace.runs[0], cloud: true, balance: { remaining_quota: 888 } };
  const runs = [
    { ...receipt, account: '旧账号' },
    { ...receipt, current_binding: false },
    { ...receipt, current_binding: true, balance: { remaining_quota: 123 } },
  ];
  await page.route('**/web/workspace', route => route.fulfill({ json: { ...workspace, runs } }));
  await page.reload();
  await page.waitForSelector('#results [data-do="account:0"]');
  assert.match(await page.innerText('#results'), /123 额度/);
  assert.doesNotMatch(await page.innerText('#results'), /888/);
  await action('account:0');
  assert.match(await page.innerText('#drawer'), /123 额度/);
  assert.doesNotMatch(await page.innerText('#drawer'), /888/);
  await close();
  await page.setViewportSize({ width: 390, height: 740 });
  await click('.dock a[href="/#cloud"]');
  await action('tab:2');
  await page.waitForSelector('[data-do="device:0"]');
  await open('member#notices');
  await page.waitForSelector('#m-content :text("暂无站内消息")');
  const now = Math.floor(Date.now() / 1000);
  const order = { order_no: 'demo', tier_name: '会员', months: 1, pay_cents: 1200,
    status: 'pending', created_at: now, expires_at: now + 30, remaining_seconds: 30 };
  await page.route('**/web/membership', r => r.fulfill({ json: { alipay_qr: 'data:,' } }));
  await page.route('**/web/membership/history', r => r.fulfill({ json: { items: [] } }));
  await page.route('**/web/billing/orders', r => r.fulfill({ json: { orders: [order] } }));
  await page.route('**/web/billing/orders/demo', r => r.fulfill({ json: order }));
  await page.clock.install({ time: new Date(now * 1000) });
  await open('member#orders');
  await page.getByRole('button', { name: '详情', exact: true }).click();
  await page.waitForSelector('.m-qr');
  await page.clock.fastForward(31000);
  assert.equal(await page.locator('.m-qr').count(), 0);
  assert.match(await page.innerText('#m-detail'), /请勿付款/);
  await page.getByRole('button', { name: '刷新订单' }).click();
  await page.waitForSelector('#m-detail :text("请勿付款")');
  assert.equal(await page.locator('.m-qr').count(), 0);
  await open('notify');
  await click('[data-theme-toggle]');
  await click('#add-channel');
  await page.selectOption('#channel-kind', 'webhook');
  await page.waitForSelector('[data-editor="webhook"]');
  await close();
  await open('admin');
  await page.fill('#tenant-search', 'unknown');
  await page.waitForSelector('#tenant-empty');
  await page.fill('#tenant-search', 'demo');
  await page.waitForSelector('[data-tenant-email]');
  await click('.confirm-action-neutral summary');
  assert.equal(await page.locator('.confirm-action-neutral').evaluate((el) => el.open), true);
  assert.deepEqual(errors, []);
});
