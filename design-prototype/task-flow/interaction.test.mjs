import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { JSDOM, VirtualConsole } from 'jsdom';
const html = readFileSync(new URL('../task-editor.html', import.meta.url), 'utf8');
const pause = ms => new Promise(r => setTimeout(r, ms));
async function start(saved) {
  const errors = [];
  const console = new VirtualConsole();
  console.on('jsdomError', e => { if (e.type !== 'css-parsing') errors.push(e.message); });
  const dom = new JSDOM(html, { url: 'http://localhost/', runScripts: 'dangerously', pretendToBeVisual: true, virtualConsole: console, beforeParse(w) {
    w.structuredClone = structuredClone;
    w.matchMedia = () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
    w.HTMLDialogElement.prototype.showModal = function() { this.open = true; };
    w.HTMLDialogElement.prototype.close = function() { this.open = false; };
    w.HTMLElement.prototype.scrollIntoView = function() {};
    if (saved) w.localStorage.setItem('timerbox.design.current-ui.v1', saved);
  }});
  await pause(60);
  const d = dom.window.document;
  return { dom, d, errors,
    async click(text, root = d) { const b = [...root.querySelectorAll('button')].find(b => b.textContent.trim() === text && !b.disabled); assert.ok(b, 'button exists and is enabled ' + text); b.click(); await pause(25); },
    async input(el, value) { assert.ok(el); const p = el.tagName === 'TEXTAREA' ? dom.window.HTMLTextAreaElement.prototype : dom.window.HTMLInputElement.prototype; Object.getOwnPropertyDescriptor(p, 'value').set.call(el, value); el.dispatchEvent(new dom.window.Event('input', { bubbles: true })); await pause(25); },
    saved() { return JSON.parse(dom.window.localStorage.getItem('timerbox.design.current-ui.v1')); },
    close() { dom.window.close(); assert.deepEqual(errors, []); }
  };
}
async function openPrompt(t, label) {
  const button = [...t.d.querySelectorAll('.agent-prompts button')].find(b => b.querySelector('strong')?.textContent.trim() === label);
  assert.ok(button, 'prompt exists ' + label);
  button.click(); await pause(25);
}
async function openConversation(t) {
  t.d.querySelector('.floating-pet').click(); await pause(480);
  await openPrompt(t, '创建一个新任务');
  await t.click('开始描述任务', t.d.querySelector('.agent-panel'));
}

test('real app shell and create modal retain current component structure', async () => {
  const t = await start();
  try {
    assert.equal(t.d.querySelectorAll('.task-head').length, 4);
    assert.equal(t.d.querySelectorAll('.workspace-nav button').length, 4);
    assert.ok(t.d.querySelector('.schedule-board .day-plot'));
    await t.click('新建任务');
    assert.equal(t.d.querySelectorAll('.create-types button').length, 4);
    assert.ok(t.d.querySelector('.create-card .create-time textarea'));
    t.d.querySelector('.create-card button[aria-label="关闭"]').click(); await pause(25);
    assert.equal(t.d.querySelector('.create-card'), null);
    assert.equal(t.d.querySelector('.prototype-confirm'), null);
  } finally { t.close(); }
});

test('create saves selected accounts and schedule, closes and provides feedback', async () => {
  const t = await start();
  try {
    await t.click('新建任务');
    t.d.querySelector('.account-pick input').click(); await pause(20);
    await t.input(t.d.querySelector('.create-name input'), '新增演示计划');
    await t.input(t.d.querySelector('.create-time textarea'), '10:15 21:30');
    await t.click('创建任务'); await pause(450);
    assert.equal(t.d.querySelector('.create-card'), null);
    assert.match(t.d.querySelector('.prototype-toast').textContent, /已创建 1 项/);
    const task = t.saved().at(-1);
    assert.equal(task.name, '新增演示计划'); assert.equal(task.account_id, 'acc-1');
    assert.deepEqual(task.schedule.times, ['10:15','21:30']);
    assert.ok(!JSON.stringify(t.saved()).includes('password'));
  } finally { t.close(); }
});

test('conversation creates a reviewed workweek task through the existing task service', async () => {
  const t = await start();
  try {
    await openConversation(t);
    await t.click('工作日早上 9 点给主账号刷步'); await pause(520);
    assert.ok(t.d.querySelector('.conversation-draft'));
    assert.equal(t.d.querySelector('.conversation-draft select').value, 'acc-1');
    assert.equal(t.d.querySelector('.conversation-draft input[type="time"]').value, '09:00');
    assert.equal(t.d.querySelectorAll('.draft-days button[aria-pressed="true"]').length, 5);
    assert.equal(t.saved(), null);
    await t.click('确认并启用'); await pause(450);
    assert.ok(t.d.querySelector('.agent-panel'));
    assert.ok(t.d.querySelector('.conversation-success'));
    const task = t.saved().at(-1);
    assert.equal(task.kind, 'zepp-step');
    assert.equal(task.account_id, 'acc-1');
    assert.deepEqual(task.schedule, { times: ['09:00'], weekdays: [1,2,3,4,5], jitter_mins: 10 });
  } finally { t.close(); }
});

test('conversation exposes AI parsing status and local fallback without exposing credentials', async () => {
  const t = await start();
  try {
    await openConversation(t);
    assert.match(t.d.querySelector('.conversation-head').textContent, /AI 解析已启用/);
    await t.click('AI 解析已启用');
    assert.match(t.d.querySelector('.ai-info-panel').textContent, /密码、令牌和执行日志不会发送/);
    await t.click('切换本地规则');
    assert.match(t.d.querySelector('.conversation-head').textContent, /本地规则/);
    await t.input(t.d.querySelector('[aria-label="描述你想创建的任务"]'), '每天早上 9 点给主账号刷步');
    t.d.querySelector('[aria-label="发送"]').click(); await pause(220);
    assert.ok(t.d.querySelector('.conversation-draft'));
    assert.match(t.d.querySelector('.conversation-draft').textContent, /AI 生成的任务草稿/);
    assert.equal(t.saved(), null);
  } finally { t.close(); }
});

test('global AI manager opens with current page context and safe capability copy', async () => {
  const t = await start();
  try {
    t.d.querySelector('.floating-pet').click(); await pause(480);
    assert.ok(t.d.querySelector('.agent-panel'));
    assert.match(t.d.querySelector('.agent-context').textContent, /任务计划/);
    assert.match(t.d.querySelector('.agent-body').textContent, /密码、令牌和完整日志不会发送/);
    assert.equal(t.d.querySelectorAll('.agent-prompts button').length, 3);
  } finally { t.close(); }
});

test('anime pet switches to a wave on hover and reacts briefly before opening chat', async () => {
  const t = await start();
  try {
    const pet = t.d.querySelector('.floating-pet');
    assert.ok(pet.querySelector('.floating-pet-art').style.backgroundImage.startsWith('url("data:image/png;base64,'));
    pet.dispatchEvent(new t.dom.window.MouseEvent('mouseover', { bubbles: true })); await pause(25);
    assert.ok(pet.querySelector('.pet-art-wave'));
    pet.dispatchEvent(new t.dom.window.MouseEvent('mouseout', { bubbles: true })); await pause(25);
    pet.click(); await pause(80);
    assert.ok(pet.classList.contains('is-reacting'));
    assert.ok(pet.querySelector('.pet-art-click'));
    await pause(380); assert.ok(t.d.querySelector('.agent-panel'));
  } finally { t.close(); }
});

test('global AI manager shows query results and routes creation into the same panel', async () => {
  const t = await start();
  try {
    t.d.querySelector('.floating-pet').click(); await pause(480);
    await openPrompt(t, '查看今天的安排');
    assert.ok(t.d.querySelector('.agent-result-card'));
    assert.equal(t.d.querySelectorAll('.agent-task-row').length, 3);
    t.d.querySelector('.agent-panel button[aria-label="关闭盒仔玥玥"]').click(); await pause(25);
    t.d.querySelector('.floating-pet').click(); await pause(480);
    await t.input(t.d.querySelector('[aria-label="向盒仔玥玥提问"]'), '创建一个刷步任务');
    t.d.querySelector('[aria-label="发送消息"]').click(); await pause(30);
    assert.ok(t.d.querySelector('.agent-action-card'));
    await t.click('开始描述任务', t.d.querySelector('.agent-panel'));
    assert.ok(t.d.querySelector('.agent-panel .conversation-card'));
    assert.ok(t.d.querySelector('.agent-panel .conversation-card-embedded'));
  } finally { t.close(); }
});

test('global AI manager keeps task creation inside the reviewed conversation', async () => {
  const t = await start();
  try {
    t.d.querySelector('.floating-pet').click(); await pause(480);
    await openPrompt(t, '创建一个新任务');
    await t.click('开始描述任务', t.d.querySelector('.agent-panel'));
    assert.ok(t.d.querySelector('.conversation-card'));
    assert.ok(t.d.querySelector('.agent-panel'));
    assert.ok(t.d.querySelector('.agent-panel .conversation-card-embedded'));
    assert.equal(t.saved(), null);
  } finally { t.close(); }
});

test('conversation asks for a missing account and supports follow-up edits', async () => {
  const t = await start();
  try {
    await openConversation(t);
    await t.input(t.d.querySelector('[aria-label="描述你想创建的任务"]'), '每天早上 9 点刷步');
    t.d.querySelector('[aria-label="发送"]').click(); await pause(520);
    assert.equal(t.d.querySelector('.conversation-draft select').value, '');
    assert.equal(t.d.querySelector('.conversation-actions .btn-primary').disabled, true);
    const select = t.d.querySelector('.conversation-draft select');
    select.value = 'acc-2'; select.dispatchEvent(new t.dom.window.Event('change', { bubbles: true })); await pause(25);
    await t.input(t.d.querySelector('[aria-label="描述你想创建的任务"]'), '改成晚上 8 点');
    t.d.querySelector('[aria-label="发送"]').click(); await pause(520);
    assert.equal(t.d.querySelector('.conversation-draft input[type="time"]').value, '20:00');
    await t.click('确认并启用'); await pause(450);
    assert.equal(t.saved().at(-1).account_id, 'acc-2');
    assert.deepEqual(t.saved().at(-1).schedule.times, ['20:00']);
  } finally { t.close(); }
});

test('conversation reads Chinese number words in a time', async () => {
  const t = await start();
  try {
    await openConversation(t);
    await t.input(t.d.querySelector('[aria-label="描述你想创建的任务"]'), '每天早上九点半给主账号刷步');
    t.d.querySelector('[aria-label="发送"]').click(); await pause(520);
    assert.equal(t.d.querySelector('.conversation-draft input[type="time"]').value, '09:30');
  } finally { t.close(); }
});

test('conversation keeps an incomplete draft while asking for the execution time', async () => {
  const t = await start();
  try {
    await openConversation(t);
    await t.input(t.d.querySelector('[aria-label="描述你想创建的任务"]'), '每天给主账号刷步');
    t.d.querySelector('[aria-label="发送"]').click(); await pause(520);
    assert.equal(t.d.querySelector('.conversation-draft input[type="time"]').value, '');
    await t.input(t.d.querySelector('[aria-label="描述你想创建的任务"]'), '早上九点');
    t.d.querySelector('[aria-label="发送"]').click(); await pause(520);
    assert.equal(t.d.querySelector('.conversation-draft input[type="time"]').value, '09:00');
    assert.equal(t.d.querySelector('.conversation-draft select').value, 'acc-1');
  } finally { t.close(); }
});

test('conversation explains one-time schedules that the current task model cannot represent', async () => {
  const t = await start();
  try {
    await openConversation(t);
    await t.input(t.d.querySelector('[aria-label="描述你想创建的任务"]'), '明天早上 9 点给主账号刷步');
    t.d.querySelector('[aria-label="发送"]').click(); await pause(520);
    assert.equal(t.d.querySelector('.conversation-draft'), null);
    assert.match(t.d.querySelector('.conversation-messages').textContent, /只支持按星期重复/);
    assert.equal(t.saved(), null);
  } finally { t.close(); }
});

test('edit requires explicit save, shows saving and survives reopening and refresh', async () => {
  const t = await start();
  try {
    await t.click('每日刷步 · 主号');
    await t.input(t.d.querySelector('.drawer-name'), '明确保存的计划');
    assert.equal(t.saved(), null);
    await t.input(t.d.querySelector('.plan-drawer textarea'), '17:20');
    await t.click('保存修改');
    assert.match(t.d.querySelector('.prototype-save').textContent, /保存中/);
    await pause(450);
    assert.match(t.d.querySelector('.prototype-save').textContent, /已保存/);
    assert.equal(t.saved()[0].name, '明确保存的计划');
    assert.deepEqual(t.saved()[0].schedule.times, ['17:20']);
    await t.click('关闭', t.d.querySelector('.prototype-save'));
    await t.click('明确保存的计划');
    assert.equal(t.d.querySelector('.drawer-name').value, '明确保存的计划');
    const reloaded = await start(JSON.stringify(t.saved()));
    try { assert.match(reloaded.d.querySelector('.task-name').textContent, /明确保存/); } finally { reloaded.close(); }
  } finally { t.close(); }
});

test('cancel protects drafts, continue keeps input and discard retains original task', async () => {
  const t = await start();
  try {
    await t.click('每日刷步 · 主号'); await t.input(t.d.querySelector('.drawer-name'), '临时草稿');
    await t.click('取消'); await t.click('继续编辑');
    assert.equal(t.d.querySelector('.drawer-name').value, '临时草稿');
    await t.click('取消'); await t.click('放弃修改');
    assert.equal(t.d.querySelector('.plan-drawer'), null);
    await t.click('每日刷步 · 主号'); assert.equal(t.d.querySelector('.drawer-name').value, '每日刷步 · 主号');
  } finally { t.close(); }
});

test('invalid schedule is not saved and retry after correcting it succeeds', async () => {
  const t = await start();
  try {
    await t.click('每日刷步 · 主号'); await t.input(t.d.querySelector('.plan-drawer textarea'), '25:99');
    await t.click('保存修改'); assert.equal(t.saved(), null);
    assert.match(t.d.querySelector('.prototype-error').textContent, /无效/);
    await t.input(t.d.querySelector('.plan-drawer textarea'), '18:45'); await t.click('保存修改'); await pause(450);
    assert.deepEqual(t.saved()[0].schedule.times, ['18:45']);
  } finally { t.close(); }
});

test('storage failure keeps edits and lets the user retry', async () => {
  const t = await start();
  try {
    await t.click('每日刷步 · 主号'); await t.input(t.d.querySelector('.drawer-name'), '失败重试计划');
    const real = t.dom.window.Storage.prototype.setItem;
    t.dom.window.Storage.prototype.setItem = () => { throw new Error('quota'); };
    await t.click('保存修改'); await pause(450);
    assert.match(t.d.querySelector('.prototype-error').textContent, /保存失败/);
    assert.equal(t.d.querySelector('.drawer-name').value, '失败重试计划');
    t.dom.window.Storage.prototype.setItem = real;
    await t.click('保存修改'); await pause(450); assert.equal(t.saved()[0].name, '失败重试计划');
  } finally { t.close(); }
});

test('new task dirty close keeps the form mounted until discard', async () => {
  const t = await start();
  try {
    await t.click('新建任务'); await t.input(t.d.querySelector('.create-name input'), '保留新建草稿');
    t.d.querySelector('.create-card button[aria-label="关闭"]').click(); await pause(25);
    assert.ok(t.d.querySelector('.task-unsaved-dialog'));
    await t.click('继续编辑'); assert.equal(t.d.querySelector('.create-name input').value, '保留新建草稿');
    t.d.querySelector('.create-card button[aria-label="关闭"]').click(); await pause(25);
    await t.click('放弃创建'); assert.equal(t.d.querySelector('.create-card'), null);
    assert.equal(t.d.querySelectorAll('.task-head').length, 4);
  } finally { t.close(); }
});

test('search, paused filter, theme and log navigation remain interactive', async () => {
  const t = await start();
  try {
    await t.click('已暂停', t.d.querySelector('.task-filter')); assert.equal(t.d.querySelectorAll('.task-head').length, 1);
    await t.click('全部', t.d.querySelector('.task-filter'));
    await t.input(t.d.querySelector('.task-search input'), '备用号'); assert.equal(t.d.querySelectorAll('.task-head').length, 1);
    await t.click('深色'); assert.equal(t.d.documentElement.dataset.theme, 'dark');
    await t.click('执行', t.d.querySelector('.task-actions')); await pause(900);
    await t.click('执行日志', t.d.querySelector('nav')); assert.match(t.d.querySelector('#view-logs').textContent, /每日刷步 · 备用号/);
  } finally { t.close(); }
});


test('save and close commits once and returns to the list', async () => {
  const t = await start();
  try {
    await t.click('每日刷步 · 主号'); await t.input(t.d.querySelector('.drawer-name'), '保存并关闭演示');
    await t.click('取消'); await t.click('保存并关闭'); await pause(450);
    assert.equal(t.d.querySelector('.plan-drawer'), null);
    assert.equal(t.saved()[0].name, '保存并关闭演示');
    assert.match(t.d.querySelector('.prototype-toast').textContent, /已保存/);
  } finally { t.close(); }
});

test('run all produces one demo record per enabled local task', async () => {
  const t = await start();
  try {
    await t.click('执行本机任务'); await pause(2600);
    await t.click('执行日志', t.d.querySelector('nav'));
    const text = t.d.querySelector('#view-logs').textContent;
    assert.match(text, /每日刷步 · 主号/);
    assert.match(text, /每日刷步 · 备用号/);
    assert.match(text, /AgentRouter · 每日核验/);
    assert.ok(!text.includes('晚间刷步'));
  } finally { t.close(); }
});


