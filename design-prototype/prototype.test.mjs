import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { JSDOM } from 'jsdom';

const dir = fileURLToPath(new URL('.', import.meta.url));
const html = readFileSync(dir + 'index.html', 'utf8');
const scripts = [readFileSync(dir + 'icons.js', 'utf8'), readFileSync(dir + 'prototype.js', 'utf8')];
function start() {
  const dom = new JSDOM(html, { runScripts: 'dangerously', url: 'file://' + dir + 'index.html', beforeParse(w) {
    w.HTMLDialogElement.prototype.showModal = function () { this.setAttribute('open', ''); };
    w.HTMLDialogElement.prototype.close = function () { this.removeAttribute('open'); };
    w.HTMLElement.prototype.scrollIntoView = function () {};
    w.scrollTo = function () {};
  } });
  dom.window.eval(scripts.join('\n'));
  const { document } = dom.window;
  return { dom, document, click(action) {
    const button = [...document.querySelectorAll('[data-a]')].find(b => b.dataset.a === action && !b.disabled);
    assert.ok(button, 'interactive control exists: ' + action);
    button.click();
  }, submit() {
    const button = document.querySelector('dialog button[type=submit]');
    assert.ok(button, 'dialog has a submit action'); button.click();
  } };
}

test('desktop task creation syncs to cloud and remote execution returns to desktop logs', async () => {
  const t = start();
  try {
    t.click('new');
    t.document.querySelector('[name=name]').value = '原型验收任务';
    t.submit();
    t.document.querySelector('[name=time0]').value = '17:45';
    t.submit();
    t.click('place:1'); t.submit();
    assert.match(t.document.querySelector('#app').textContent, /原型验收任务/);
    t.click('go:1'); t.click('go:1:任务');
    assert.match(t.document.querySelector('#app').textContent, /原型验收任务/);
    t.click('run:10');
    await new Promise(resolve => setTimeout(resolve, 2350));
    t.click('go:0'); t.click('go:0:执行日志');
    assert.match(t.document.querySelector('.setting-row').textContent, /原型验收任务[\s\S]*成功[\s\S]*云端作业/);
    t.click('go:1'); t.click('go:1:任务');
    const completed = [...t.document.querySelectorAll('.task')].find(x => x.querySelector('.task-name')?.textContent === '原型验收任务');
    assert.match(completed.querySelector('.task-actions').textContent, /看结果/, 'cloud task cannot run twice in one business day');
  } finally { t.dom.window.close(); }
});

test('execution history opens the task associated with the selected record', () => {
  const t = start();
  try {
    t.click('go:0'); t.click('go:0:执行日志'); t.click('log:0');
    assert.match(t.document.querySelector('dialog').textContent, /AgentRouter 签到[\s\S]*任务详情/);
  } finally { t.dom.window.close(); }
});

test('unverified cloud result is quarantined until a user confirms it', () => {
  const t = start();
  try {
    t.click('go:1');
    assert.match(t.document.querySelector('#app').textContent, /结果待核实/);
    t.click('detail:5');
    assert.match(t.document.querySelector('dialog').textContent, /避免重复提交/);
    t.click('verify:5'); t.submit();
    assert.match(t.document.querySelector('#app').textContent, /星河 API 签到[\s\S]*成功/);
  } finally { t.dom.window.close(); }
});

test('expired site authorization is restored by the existing account action', () => {
  const t = start();
  try {
    t.click('go:0'); t.click('go:0:账号');
    t.click('renew:5');
    t.submit();
    assert.match(t.document.querySelector('#app').textContent, /已授权/);
    t.click('go:0:计划');
    const row = [...t.document.querySelectorAll('.task')].find(x => x.querySelector('.task-name')?.textContent === '青云 API 签到');
    assert.match(row.querySelector('.task-actions').textContent, /查看/);
    const enable = t.document.querySelector('[data-switch="task:6"]');
    enable.checked = true;
    enable.dispatchEvent(new t.dom.window.Event('change', { bubbles: true }));
    const enabled = [...t.document.querySelectorAll('.task')].find(x => x.querySelector('.task-name')?.textContent === '青云 API 签到');
    assert.match(enabled.querySelector('.task-actions').textContent, /运行/);
  } finally { t.dom.window.close(); }
});

test('generated pairing code can reconnect the desk to shared cloud tasks', () => {
  const t = start();
  try {
    t.click('go:1'); t.click('go:1:设备'); t.click('disconnect:0'); t.submit();
    t.click('go:0'); t.click('go:0:云端');
    assert.match(t.document.querySelector('#app').textContent, /未连接/);
    t.click('go:1'); t.click('go:1:设备');
    t.click('code');
    const code = t.document.querySelector('.code-display strong').textContent;
    t.click('go:0'); t.click('go:0:云端');
    t.click('pair');
    t.document.querySelector('[name=code]').value = code;
    t.submit();
    assert.match(t.document.querySelector('#app').textContent, /已连接/);
  } finally { t.dom.window.close(); }
});

test('notification channels and site operations use working demo actions', () => {
  const t = start();
  try {
    t.click('go:1'); t.click('go:1:通知'); t.click('channel:new');
    const kind = t.document.querySelector('[name=kind]');
    kind.value = 'SMTP 邮件'; kind.dispatchEvent(new t.dom.window.Event('change', { bubbles: true }));
    t.document.querySelector('[name=from]').value = 'lin@example.com';
    t.document.querySelector('[name=target]').value = 'lin@example.com';
    t.submit(); t.click('test:1');
    assert.match(t.document.querySelector('#app').textContent, /测试通知[\s\S]*已送达/);
    t.click('go:2'); t.click('ban:1'); t.submit();
    t.click('go:1'); assert.match(t.document.querySelector('#app').textContent, /已被封禁/);
    t.click('go:2'); t.click('ban:1'); t.submit();
    t.click('go:2:平台运维'); t.click('pause:0'); t.submit();
    assert.match(t.document.querySelector('#app').textContent, /New API[\s\S]*已暂停/);
  } finally { t.dom.window.close(); }
});

test('account page searches linked accounts and adds a Zepp Life account', () => {
  const t = start();
  try {
    t.click('go:0'); t.click('go:0:账号');
    assert.match(t.document.querySelector('#app').textContent, /Zepp Life/);
    for (const panel of t.document.querySelectorAll('.account-panel')) {
      assert.ok(panel.querySelector('.account-items'), 'account rows use the inset content container');
      for (const row of panel.querySelectorAll('.setting-row')) assert.ok(row.closest('.account-items'));
    }
    const search = t.document.querySelector('[data-account-search]');
    search.value = 'AgentRouter'; search.dispatchEvent(new t.dom.window.Event('input', { bubbles: true }));
    assert.match(t.document.querySelector('#app').textContent, /AgentRouter/);
    const accountGroups = [...t.document.querySelectorAll('.panel')].map(p => p.textContent).join('');
    assert.doesNotMatch(accountGroups, /lin@example\.com/);
    t.click('add');
    t.document.querySelector('[name=label]').value = 'demo-zepp';
    t.document.querySelector('[name=password]').value = 'demo-password';
    t.submit();
    assert.match(t.document.querySelector('#app').textContent, /Zepp Life · demo-zepp/);
  } finally { t.dom.window.close(); }
});

test('same-platform assets and execution records stay tied to their login account', () => {
  const t = start();
  try {
    t.click('go:0'); t.click('go:0:执行日志');
    const workbuddyCards = [...t.document.querySelectorAll('.wallet-card')].filter(card => card.textContent.includes('WorkBuddy'));
    assert.equal(workbuddyCards.length, 2);
    assert.match(workbuddyCards[0].textContent, /lin@example\.com[\s\S]*3,820/);
    assert.match(workbuddyCards[1].textContent, /demo2@example\.com[\s\S]*1,240/);

    const accountSelect = t.document.querySelector('[data-log-account]');
    accountSelect.value = '8';
    accountSelect.dispatchEvent(new t.dom.window.Event('change', { bubbles: true }));
    const historyPanel = [...t.document.querySelectorAll('.panel')].find(panel => panel.querySelector('.panel-head h2')?.textContent === '执行记录');
    assert.equal(historyPanel.querySelectorAll('.setting-row').length, 1);
    assert.match(historyPanel.textContent, /demo2@example\.com/);
    assert.doesNotMatch(historyPanel.textContent, /lin@example\.com/);
    t.click('log:2');
    assert.match(t.document.querySelector('dialog').textContent, /demo2@example\.com/);
  } finally { t.dom.window.close(); }
});

test('plan summaries open the matching task filter and show persistent next steps', () => {
  const t = start();
  try {
    assert.match(t.document.querySelector('#app').textContent, /有 1 项需要处理/);
    t.click('filter:已启用');
    assert.match(t.document.querySelector('.list-hint').textContent, /正在查看已启用/);
    assert.ok([...t.document.querySelectorAll('.task')].every(row => !row.classList.contains('off')));
  } finally { t.dom.window.close(); }
});

test('task wizard identifies an unsaved draft and setting changes show saved feedback', () => {
  const t = start();
  try {
    t.click('new');
    assert.match(t.document.querySelector('.draft-state').textContent, /新建计划 · 未保存/);
    t.click('close');
    t.click('go:0:设置');
    const toggle = t.document.querySelector('[data-switch="dark"]');
    toggle.checked = !toggle.checked;
    toggle.dispatchEvent(new t.dom.window.Event('change', { bubbles: true }));
    assert.match([...t.document.querySelectorAll('.setting-row')].find(row => row.textContent.includes('深色外观')).textContent, /已保存/);
  } finally { t.dom.window.close(); }
});
