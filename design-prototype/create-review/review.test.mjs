import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { JSDOM } from 'jsdom';
import { setTimeout as pause } from 'node:timers/promises';

const html = readFileSync(new URL('../create-review.html', import.meta.url), 'utf8');
async function setup(t) {
  const dom = new JSDOM(html, {
    url: 'http://localhost/',
    runScripts: 'dangerously',
    pretendToBeVisual: true,
    beforeParse(w) {
      w.HTMLElement.prototype.scrollIntoView = () => {};
      w.HTMLDialogElement.prototype.showModal = function () {
        this.open = true;
      };
      w.HTMLDialogElement.prototype.close = function () {
        this.open = false;
      };
    },
  });
  t.after(() => dom.window.close());
  const d = dom.window.document;
  await pause(50);
  const get = (selector) => d.querySelector(selector);
  const click = async (selector) => {
    get(selector).click();
    await pause(25);
  };
  return { get, click, submit: get('[type=submit]') };
}

test('刷步选账号后可创建，错峰仅在多选时显示，切换类型保留草稿', async (t) => {
  const { get, click, submit } = await setup(t);
  assert.ok(submit.disabled);
  await click('.account-pick input');
  assert.ok(!submit.disabled);
  await click('.expand');
  assert.equal(get('[aria-label="多账号错峰分钟数"]'), null);
  await click('.account-pick:last-child input');
  assert.ok(get('[aria-label="多账号错峰分钟数"]'));
  await click('.week-preset:nth-child(2)');
  assert.match(get('.forecast').textContent, /工作日/);
  for (const [n, label] of [
    [2, '绑定账号并创建'],
    [3, '登录 WorkBuddy'],
    [4, '创建提醒'],
    [1, '创建 2 条任务'],
  ]) {
    await click('.kinds button:nth-child(' + n + ')');
    assert.equal(submit.textContent, label);
  }
  assert.match(get('.forecast').textContent, /工作日/);
  await click('[type=submit]');
  assert.match(get('.review-end').textContent, /已模拟创建 2 条任务/);
});

test('删除全部时点时禁止提交，退出可继续编辑', async (t) => {
  const { get, click, submit } = await setup(t);
  await click('.account-pick input');
  for (let i = 0; i < 3; i++) await click('.slots button');
  assert.ok(submit.disabled);
  assert.ok(get('textarea[aria-invalid=true]'));
  await click('.cancel');
  await click('.task-unsaved-dialog .btn-primary');
  assert.ok(get('.account-pick input').checked);
  assert.equal(get('textarea').value, '');
});

test('逐个添加时从小时跳到分钟，保留刚输入的两位小时', async (t) => {
  const { get, click } = await setup(t);
  await click('.add-slot');
  await pause(80);
  const hour = get('[aria-label="小时"]');
  const w = hour.ownerDocument.defaultView;
  hour.focus();
  Object.getOwnPropertyDescriptor(w.HTMLInputElement.prototype, 'value').set.call(hour, '15');
  hour.dispatchEvent(new w.Event('input', { bubbles: true }));
  await pause(25);
  assert.equal(hour.value, '15');
  await click('.time-panel-actions button');
  assert.match(get('textarea').value, /15:30/);
});
