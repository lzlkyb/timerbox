import assert from 'node:assert/strict';
import test from 'node:test';
import { readFileSync } from 'node:fs';
import { JSDOM, VirtualConsole } from 'jsdom';
const html = readFileSync(new URL('../task-editor.html', import.meta.url), 'utf8');
const pause = ms => new Promise(r => setTimeout(r, ms));
/** 轮询等到条件成立；比固定等待稳 */
async function until(check, what, timeout = 5000) {
  const end = Date.now() + timeout;
  for (;;) {
    const value = check();
    if (value) return value;
    if (Date.now() > end) assert.fail('timed out waiting for ' + what);
    await pause(30);
  }
}
async function start(saved, { clock = false, plan = false, spots } = {}) {
  const errors = [];
  const console = new VirtualConsole();
  console.on('jsdomError', e => { if (e.type !== 'css-parsing') errors.push(e.message); });
  const dom = new JSDOM(html, { url: 'http://localhost/' + (plan ? '?plan=1' : ''), runScripts: 'dangerously', pretendToBeVisual: true, virtualConsole: console, beforeParse(w) {
    w.structuredClone = structuredClone;
    w.matchMedia = () => ({ matches: false, addEventListener() {}, removeEventListener() {} });
    w.HTMLDialogElement.prototype.showModal = function() { this.open = true; };
    w.HTMLDialogElement.prototype.close = function() { this.open = false; };
    w.HTMLElement.prototype.scrollIntoView = function() {};
    if (clock) {
      // 长定时器（睡眠、彩蛋）缩到 40ms，有没有到点由测试拨动的时钟决定
      const realNow = w.Date.now.bind(w.Date); const realSetTimeout = w.setTimeout.bind(w); let extra = 0;
      w.Date.now = () => realNow() + extra;
      w.setTimeout = (fn, ms, ...args) => realSetTimeout(fn, ms > 20000 ? 40 : ms, ...args);
      w.__advance = ms => { extra += ms; };
    }
    if (spots) w.localStorage.setItem('timerbox.pet.spot.v1', JSON.stringify(spots));
    if (saved) w.localStorage.setItem(plan ? 'timerbox.design.plan-ui.v1' : 'timerbox.design.current-ui.v1', saved);
  }});
  await pause(60);
  const d = dom.window.document;
  return { dom, d, errors,
    async click(text, root = d) { const b = [...root.querySelectorAll('button')].find(b => b.textContent.trim() === text && !b.disabled); assert.ok(b, 'button exists and is enabled ' + text); b.click(); await pause(25); },
    async input(el, value) { assert.ok(el); const p = el.tagName === 'TEXTAREA' ? dom.window.HTMLTextAreaElement.prototype : dom.window.HTMLInputElement.prototype; Object.getOwnPropertyDescriptor(p, 'value').set.call(el, value); el.dispatchEvent(new dom.window.Event('input', { bubbles: true })); await pause(25); },
    // 输入框要走原型上的 setter，否则 React 的取值追踪认为值没变，不触发 onChange
    async change(el, value) { assert.ok(el); if (el.tagName === 'INPUT') Object.getOwnPropertyDescriptor(dom.window.HTMLInputElement.prototype, 'value').set.call(el, value); else el.value = value; el.dispatchEvent(new dom.window.Event('change', { bubbles: true })); await pause(25); },
    saved() { return JSON.parse(dom.window.localStorage.getItem('timerbox.design.current-ui.v1')); },
    close() { dom.window.close(); assert.deepEqual(errors, []); }
  };
}
const stage = t => t.d.querySelector('.pet-stage');
const petState = t => [stage(t)?.dataset.state, stage(t)?.dataset.clip];
const panel = t => t.d.querySelector('.agent-panel');
const cards = (t, selector) => [...t.d.querySelectorAll('.agent-body ' + selector)];
const lastTurn = t => [...t.d.querySelectorAll('.agent-turn')].at(-1);
const lastPlan = t => cards(t, '.agent-plan-card').at(-1);
const askInput = t => t.d.querySelector('[aria-label="向盒仔玥玥提问"]');
const text = (t, selector) => t.d.querySelector(selector)?.textContent ?? '';
/** 最后一条玥玥回复 */
const reply = t => [...t.d.querySelectorAll('.agent-message-assistant .agent-bubble')].at(-1)?.textContent ?? '';
async function openPrompt(t, label) {
  const button = [...t.d.querySelectorAll('.agent-prompts button')].find(b => b.querySelector('strong')?.textContent.trim() === label);
  assert.ok(button, 'prompt exists ' + label);
  button.click();
}
async function openPanel(t) {
  stage(t).click();
  await until(() => panel(t), 'the conversation to open');
  await pause(60);
}
/** 说一句话，等玥玥回完 */
/** 像用户那样打字：输入框拿到焦点、敲进去、发送，等玥玥回完 */
async function say(t, value) {
  const before = cards(t, '.agent-turn').length;
  askInput(t).focus();
  await t.input(askInput(t), value);
  t.d.querySelector('[aria-label="发送消息"]').click();
  await until(() => cards(t, '.agent-turn').length > before, 'the message to appear');
  await until(() => !t.d.querySelector('.agent-state-bar.is-working'), 'the reply to ' + value);
  await pause(40);
}
/** 确认最后一张计划卡，等它走出最终状态 */
async function confirm(t, label) {
  await t.click(label, lastPlan(t));
  await until(() => ['succeeded', 'failed', 'uncertain'].includes(lastPlan(t)?.dataset.phase), 'the plan to finish');
  await pause(40);
}

// ---------- 首页角色舞台 ----------

test('pet stage keeps the character in fixed layers and only the frame layer animates', async () => {
  const t = await start();
  try {
    assert.ok(stage(t).querySelector(':scope > .pet-character > .pet-shadow'));
    assert.ok(stage(t).querySelector(':scope > .pet-character > .pet-breathe > .pet-body-frame'));
    assert.ok(stage(t).querySelector('.pet-body-frame').style.backgroundImage.startsWith('url("data:image/png;base64,'));
    assert.match(stage(t).querySelector('.pet-status').textContent, /我在看今天的安排/);
    assert.deepEqual(petState(t), ['idle', 'idle']);
    // 人物容器和舞台不参与动画，帧层只动 background-position
    const css = html.slice(html.indexOf('<style>'), html.indexOf('</style>'));
    const rule = sel => css.match(new RegExp(sel.replace(/[.*+?^${}()|[\]\\]/g, '\\$&') + '\\{[^}]*\\}'))?.[0] ?? '';
    for (const sel of ['.pet-stage{', '.pet-character{']) assert.equal(/animation|transition|transform/.test(rule(sel.replace(/\{$/, ''))), false, sel + ' stays still');
    assert.doesNotMatch(rule('.pet-body-frame'), /animation|transform/);
    assert.match(rule('.pet-body-frame'), /transition:opacity (?:180ms|\.18s)/);
    const frames = css.match(/@keyframes pet-frame\{[^}]*\}[^}]*\}/)?.[0] ?? '';
    assert.match(frames, /background-position/);
    assert.equal(/transform|left|right|top|bottom/.test(frames), false);
    // 呼吸由素材负责，外层和影子都不叠加位移
    const breathe = css.match(/@keyframes pet-breathe\{[^}]*\}[^}]*\}/)?.[0] ?? '';
    assert.equal(breathe, "", "body breathing is in the source frames; no floating feet");
    assert.match(css, /@keyframes pet-idle/);
    assert.equal(stage(t).querySelector(".pet-blink-frame"), null, "no mismatched eyes over another body");
    assert.equal(/translateX/.test(breathe + rule('pet-breathe') + rule('pet-shadow')), false);
    assert.doesNotMatch(rule('pet-breathe'), /left|right/);
  } finally { t.close(); }
});

test('a saved position over a task can be reset without changing tasks', async () => {
  const t = await start(null, { spots: { plan: { x: 450, y: 340 } } });
  try {
    assert.ok(stage(t).classList.contains('is-floating'));
    const before = t.saved();
    t.d.querySelector('[aria-label="设置"]').click();
    await until(() => t.d.querySelector('.settings-directory-item[aria-label="盒仔玥玥"]'), 'pet settings');
    t.d.querySelector('.settings-directory-item[aria-label="盒仔玥玥"]').click();
    await until(() => t.d.querySelector('[data-setting-id="position"]'), 'position controls');
    await t.click('恢复默认位置');
    await t.click('返回工作区');
    await until(() => stage(t)?.classList.contains('is-anchored'), 'plan anchor');
    assert.deepEqual(t.saved(), before);
  } finally { t.close(); }
});

test('hover gaze leans the whole figure with the eyes and returns to neutral without swapping the base frame', async () => {
  const t = await start();
  try {
    const art = stage(t).querySelector('.yue-art');
    const base = art.style.backgroundImage;
    // jsdom 没有布局：给角色一个真实尺寸，鼠标才落在脸中线右侧外门槛之外
    art.getBoundingClientRect = () => ({ left: 0, top: 0, width: 200, height: 300, right: 200, bottom: 300, x: 0, y: 0, toJSON() { return {}; } });
    await pause(120);
    stage(t).dispatchEvent(new t.dom.window.MouseEvent('mouseenter', { clientX: 180 }));
    await until(() => art.dataset.tilt === '1', 'head tilt');
    assert.ok(art.querySelector('.yue-layer[data-eye="gaze"]'), 'gaze layer stays on the shared face');
    assert.ok(art.style.backgroundImage === base, 'base frame is not swapped for a fake tilt frame');
    assert.match(art.style.transform, /rotate\(3\.5deg\)/);
    stage(t).dispatchEvent(new t.dom.window.MouseEvent('mouseleave'));
    await until(() => art.dataset.tilt === '0', 'neutral pose');
    assert.ok(art.style.backgroundImage === base);
    assert.ok(!art.style.transform || art.style.transform === 'none' || /rotate\(0deg\)/.test(art.style.transform));
  } finally { t.close(); }
});

test('approaching the stage plays one greeting and busy states ignore it', async () => {
  const t = await start();
  try {
    stage(t).dispatchEvent(new t.dom.window.MouseEvent('mouseover', { bubbles: true })); await pause(50);
    assert.equal(petState(t)[1], 'look');
    await until(() => petState(t)[1] === 'greet', 'continued approach to become a greeting');
    await until(() => petState(t)[1] === "idle", "greeting to settle");
    assert.equal(petState(t)[1], 'idle');
    await openPanel(t);
    await openPrompt(t, '创建刷步任务');
    await until(() => lastPlan(t), 'the plan card');
    await say(t, '每天早上 9 点给主账号刷步');
    assert.deepEqual(petState(t), ['waitConfirm', 'waitConfirm']);
    stage(t).dispatchEvent(new t.dom.window.MouseEvent('mouseover', { bubbles: true })); await pause(25);
    assert.deepEqual(petState(t), ['waitConfirm', 'waitConfirm']);
  } finally { t.close(); }
});

test('clicking the stage focuses immediately without triggering listening', async () => {
  const t = await start();
  try {
    stage(t).click(); await pause(80);
    assert.ok(panel(t) && t.d.activeElement === askInput(t));
    assert.equal(petState(t)[0], 'idle');
    assert.equal(askInput(t).tagName, 'TEXTAREA');
    assert.ok(t.d.querySelector('.agent-mark-sprite').style.backgroundImage.startsWith('url("data:image/png;base64,'));
  } finally { t.close(); }
});

test('the stage sleeps after three quiet minutes and wakes with a stretch', async () => {
  const t = await start(null, { clock: true });
  try {
    await pause(120);
    assert.equal(petState(t)[0], 'idle');
    t.dom.window.__advance(200000);
    await until(() => petState(t)[0] === 'sleep', 'the pet to fall asleep');
    assert.match(stage(t).querySelector('.pet-status').textContent, /休息中/);
    t.d.body.dispatchEvent(new t.dom.window.Event('pointerdown', { bubbles: true }));
    await until(() => petState(t)[0] === 'wake', 'the pet to wake up');
    assert.equal(petState(t)[1], 'wake');
    await until(() => petState(t)[0] === 'idle', 'the pet to settle after waking');
  } finally { t.close(); }
});

// ---------- 会话时间线 ----------

test('conversation opens with the current page, safe capability copy and two starting points', async () => {
  const t = await start();
  try {
    await openPanel(t);
    assert.match(text(t, '.yue-context'), /任务计划/);
    assert.equal(t.d.querySelectorAll('.agent-prompts button').length, 2);
    t.d.querySelector('[aria-label="更多选项"]').click(); await pause(25);
    assert.match(text(t, '.yue-options'), /密码、令牌和完整日志不会发送/);
    assert.match(text(t, '.agent-compose-meta'), /演示数据/);
    await t.click('主动提醒');
    await t.click('模型设置');
    assert.equal(t.d.activeElement?.dataset.settingId, 'model');
    const reminders = t.d.querySelector('[aria-label="主动提醒"]');
    assert.equal(reminders.getAttribute('aria-checked'), 'true');
    reminders.click(); await pause(25);
    await t.click('返回工作区'); await openPanel(t);
    t.d.querySelector('[aria-label="更多选项"]').click(); await pause(25);
    assert.equal(t.d.querySelector('.yue-options button[aria-pressed]:nth-of-type(2)').getAttribute('aria-pressed'), 'false');
    await say(t, '帮我创建一个新任务');
    assert.match(reply(t), /哪种任务/);
    assert.equal(lastPlan(t), undefined);
  } finally { t.close(); }
});

test('a plain question goes through listening and thinking and comes back as an answer', async () => {
  const t = await start();
  try {
    await openPanel(t);
    assert.ok(t.d.activeElement === askInput(t));
    assert.equal(petState(t)[0], 'idle');
    askInput(t).focus();
    await t.input(askInput(t), '你能做什么');
    assert.equal(petState(t)[0], 'listening');
    t.d.querySelector('[aria-label="发送消息"]').click();
    await until(() => t.d.querySelector('.agent-state-bar.is-working'), 'the working state bar');
    assert.notEqual(petState(t)[0], 'thinking');
    await until(() => petState(t)[0] === 'thinking', 'delayed thinking pose');
    await until(() => reply(t).includes('查今天的安排'), 'the answer');
    assert.equal(cards(t, '.agent-result-card, .agent-plan-card').length, 0);
    assert.equal(cards(t, '.agent-followup').length, 0);
    assert.doesNotMatch(text(t, '.agent-state-line'), /正在理解/);
    await until(() => petState(t)[0] === 'idle', 'the pet to settle after speaking');
  } finally { t.close(); }
});

test('typing while the reply is still being announced hands the pose back to listening', async () => {
  const t = await start();
  try {
    await openPanel(t);
    await say(t, '你能做什么');
    assert.equal(petState(t)[0], 'speaking', 'the reply is being announced');
    await t.input(askInput(t), '那');
    assert.equal(petState(t)[0], 'listening', 'the user talking wins over the announcement');
  } finally { t.close(); }
});

test('querying the schedule returns a result card that locates tasks and keeps the thread', async () => {
  const t = await start();
  try {
    await openPanel(t);
    await openPrompt(t, '查看今天的安排');
    await until(() => cards(t, '.agent-task-row').length === 3, 'three task rows');
    assert.match(text(t, '.agent-result-card .agent-card-label'), /执行安排/);
    assert.match(reply(t), /共 3 项启用任务/);
    const names = cards(t, '.agent-task-row strong').map(node => node.textContent);
    assert.deepEqual(names.sort(), ['AgentRouter · 每日核验', '每日刷步 · 主号', '每日刷步 · 备用号'].sort());
    assert.equal(t.saved(), null);
    // 继续追问：上下文还在，上一轮的内容也还在
    await say(t, '那备用号呢？');
    assert.ok([...lastTurn(t).querySelectorAll('.agent-task-row')].some(node => /备用号/.test(node.textContent)));
    assert.match(reply(t), /下一次在/);
    assert.match(text(t, '.agent-body'), /看看今天的执行安排/);
    assert.match(text(t, '.agent-body'), /共 3 项启用任务/);
    // 从结果卡定位到任务
    const row = cards(t, '.agent-task-row').find(node => /主号/.test(node.textContent));
    row.click(); await pause(40);
    assert.match(text(t, '.yue-context'), /主号/);
    row.nextElementSibling.click(); await pause(40);
    assert.ok(panel(t) === null);
    assert.equal(t.d.querySelector('.plan-drawer .drawer-name')?.value, '每日刷步 · 主号');
  } finally { t.close(); }
});

test('recent runs come back as a card; real failures add a recovery entry and the pet stays concerned until dismissed', async () => {
  const t = await start();
  try {
    await openPanel(t);
    await say(t, '检查运行记录');
    await until(() => text(t, '.agent-result-card') && !text(t, '.agent-state-line').includes('正在理解'), 'the run list');
    assert.match(text(t, '.agent-result-card .agent-card-label'), /最近的执行记录/);
    assert.ok(cards(t, '.agent-fact').some(node => /2 天后到期/.test(node.textContent)));
    assert.equal(cards(t, '.agent-alert-card').length, 0);
    assert.doesNotMatch(reply(t), /没有成功/);

    await say(t, '立即执行主号，演示失败');
    await until(() => lastPlan(t), 'the run plan');
    assert.match(lastPlan(t).textContent, /演示失败/);
    await confirm(t, '确认执行');
    assert.equal(lastPlan(t).dataset.phase, 'failed');
    assert.equal(petState(t)[0], 'concern');
    assert.match(text(t, '.agent-alert-card'), /登录状态已失效/);
    assert.match(text(t, '.agent-state-line'), /执行未确认/);
    assert.equal(cards(t, '.agent-fact strong').some(node => /18,962/.test(node.textContent)), false, 'nothing to celebrate');
    await pause(2000);
    assert.equal(petState(t)[0], 'concern', 'concern holds until the user decides');
    await t.click('稍后处理', t.d.querySelector('.agent-alert-card'));
    await until(() => petState(t)[0] !== 'concern', 'the pet to relax');
    assert.ok(t.d.querySelector('.agent-alert-card .agent-card-footer') === null);
    // 没有写入任何执行记录
    await say(t, '解释最近的失败记录');
    assert.match(reply(t), /没有失败的执行记录/);
  } finally { t.close(); }
});

test('creating a task asks for what is missing and later answers refill the same plan card', async () => {
  const t = await start();
  try {
    await openPanel(t);
    await openPrompt(t, '创建刷步任务');
    await until(() => lastPlan(t), 'the plan card');
    assert.match(lastPlan(t).textContent, /还缺：执行时间、账号/);
    assert.equal(lastPlan(t).querySelector('.agent-plan-actions .btn-primary').disabled, true);
    assert.equal(t.saved(), null);
    await say(t, '每天早上 9 点刷步');
    assert.equal(cards(t, '.agent-plan-card').length, 1, 'still one card');
    // 卡片在回复之后的一次渲染里才换成新参数：等它，别靠固定延时（机器一忙就会偶发）
    const timeField = () => lastPlan(t).querySelector('[aria-label^="执行时间"]');
    await until(() => timeField().value === '09:00', 'the time to be filled into the card');
    assert.match(lastPlan(t).textContent, /还缺：账号/);
    await until(() => petState(t)[0] === 'idle', 'wait quietly until the next input');
    await say(t, '用备用账号');
    assert.equal(cards(t, '.agent-plan-card').length, 1);
    const accountField = () => lastPlan(t).querySelector('input[aria-label^="备用账号"]');
    await until(() => accountField().checked, 'the account to be filled into the card');
    assert.equal(lastPlan(t).querySelector('.agent-plan-actions .btn-primary').disabled, false);
    assert.deepEqual(petState(t), ['waitConfirm', 'waitConfirm']);
    assert.equal(t.saved(), null, 'nothing is saved before confirmation');
  } finally { t.close(); }
});

test('editing fields on the plan card re-validates and records the field as the user\'s own', async () => {
  const t = await start();
  try {
    await openPanel(t);
    await openPrompt(t, '创建刷步任务');
    await until(() => lastPlan(t), 'the plan card');
    await say(t, '工作日早上 9 点给主账号刷步');
    const card = () => lastPlan(t);
    assert.equal(card().querySelectorAll('input[aria-label^="主账号"]')[0].checked, true);
    assert.equal(card().querySelectorAll('input[aria-label^="备用账号"]')[0].checked, false);
    assert.equal(card().querySelectorAll('.agent-field-days button[aria-pressed="true"]').length, 5);
    await t.click('六'); await t.click('日');
    // 连点两下都不丢，且每次改动都等运行时重新校验后再看来源
    const weekField = () => card().querySelector('.agent-field:nth-child(4)').textContent;
    await until(() => card().querySelectorAll('.agent-field-days button[aria-pressed="true"]').length === 7 && /默认值/.test(weekField()), 'weekends to be selected and revalidated');
    assert.match(card().querySelector('.agent-field:nth-child(4)').textContent, /默认值/);
    await t.click('三');
    await until(() => card().querySelectorAll('.agent-field-days button[aria-pressed="true"]').length === 6 && /来自你的说明/.test(weekField()), 'Wednesday to be dropped and revalidated');
    assert.match(card().querySelector('.agent-field:nth-child(4)').textContent, /来自你的说明/);
    // 把唯一的时间清空：这一项就没了，卡片提醒还缺时间，按钮不能点
    await t.change(card().querySelector('[aria-label^="执行时间"]'), '');
    await until(() => /还缺：执行时间/.test(card().textContent), 'the empty time to be rejected');
    assert.equal(card().querySelector('.agent-plan-actions .btn-primary').disabled, true);
    // 再加一个时间补回去
    await t.click('加一个时间');
    const newTime = () => card().querySelector('[aria-label^="执行时间"]');
    await until(() => newTime(), 'a fresh time field');
    await t.change(newTime(), '18:45');
    await until(() => card().querySelector('.agent-plan-actions .btn-primary').disabled === false, 'the corrected time to pass');
    assert.match(card().querySelector('.agent-field:nth-child(3)').textContent, /18:45/);
  } finally { t.close(); }
});

test('confirming a plan shows progress and only celebrates after the saved task is read back', async () => {
  const t = await start();
  try {
    await openPanel(t);
    await openPrompt(t, '创建刷步任务');
    await until(() => lastPlan(t), 'the plan card');
    await say(t, '工作日早上 9 点给主账号刷步');
    await t.click('确认并启用', lastPlan(t));
    await until(() => lastPlan(t).dataset.phase === 'running', 'the plan to start running');
    assert.ok(lastPlan(t).querySelector('.agent-stepper li.is-active'));
    assert.equal(petState(t)[0], 'executing');
    assert.equal(cards(t, '.agent-result-card').length, 0, 'no result before the work is done');
    assert.equal(t.saved(), null);
    await until(() => lastPlan(t).dataset.phase === 'succeeded', 'the plan to finish');
    assert.equal(lastPlan(t).querySelectorAll('.agent-stepper li.is-done').length, 4);
    assert.match(text(t, '.agent-result-card'), /已重新读取/);
    assert.match(text(t, '.agent-result-card'), /已启用/);
    assert.equal(petState(t)[0], 'success');
    assert.equal(t.d.querySelector('.yue-face .yue-art').dataset.act, 'success');
    assert.match(text(t, '.agent-state-line'), /已完成 · 结果已核对/);
    const task = t.saved().at(-1);
    assert.equal(task.kind, 'zepp-step'); assert.equal(task.account_id, 'acc-1'); assert.equal(task.enabled, true);
    assert.deepEqual(task.schedule, { times: ['09:00'], weekdays: [1, 2, 3, 4, 5], jitter_mins: 10 });
    await until(() => petState(t)[0] === 'idle', 'the celebration to end');
    assert.match(text(t, '.agent-state-line'), /已完成 · 结果已核对/, 'the receipt outlives the celebration');
  } finally { t.close(); }
});

test('cancelling a plan saves nothing and releases the pet from waiting', async () => {
  const t = await start();
  try {
    await openPanel(t);
    await openPrompt(t, '创建刷步任务');
    await until(() => lastPlan(t), 'the plan card');
    await say(t, '每天早上 9 点给主账号刷步');
    await t.click('先不创建', lastPlan(t));
    assert.equal(lastPlan(t).dataset.phase, 'cancelled');
    assert.match(lastPlan(t).textContent, /已取消/);
    assert.ok(lastPlan(t).querySelector('.agent-plan-actions') === null);
    assert.equal(t.saved(), null);
    assert.doesNotMatch(stage(t).querySelector('.pet-status').textContent, /等你确认/);
    assert.notEqual(petState(t)[0], 'waitConfirm');
  } finally { t.close(); }
});

test('running now shows scope, location and side effects first, then reads the receipt before reporting success', async () => {
  const t = await start();
  try {
    await openPanel(t);
    await say(t, '立即执行主号的任务');
    await until(() => lastPlan(t), 'the run plan');
    assert.match(lastPlan(t).textContent, /立即执行一次「每日刷步 · 主号」/);
    assert.match(lastPlan(t).textContent, /在本机立即运行 1 次/);
    assert.match(lastPlan(t).textContent, /定时计划和账号配置不变/);
    assert.match(lastPlan(t).textContent, /138\*\*\*1234/);
    assert.equal(cards(t, '.agent-fact').length, 0, 'nothing has run yet');
    await t.click('再想想', lastPlan(t));
    assert.equal(lastPlan(t).dataset.phase, 'cancelled');
    await say(t, '立即执行主号的任务');
    await until(() => lastPlan(t)?.dataset.phase === 'open' && cards(t, '.agent-plan-card').length === 2, 'a fresh plan');
    await confirm(t, '确认执行');
    assert.equal(lastPlan(t).dataset.phase, 'succeeded');
    assert.match(text(t, '.agent-result-card'), /执行结果/);
    assert.match(text(t, '.agent-result-card'), /18,962 步/);
    assert.match(text(t, '.agent-result-card'), /保持不变/);
    assert.match(text(t, '.agent-result-card'), /已重新读取：新增 1 条成功记录/);
    assert.equal(petState(t)[0], 'success');
    t.d.querySelector('[aria-label="关闭盒仔玥玥"]').click(); await pause(25);
    await t.click('执行日志', t.d.querySelector('nav'));
    assert.match(text(t, '#view-logs'), /每日刷步 · 主号/);
  } finally { t.close(); }
});

test('changing a task previews before and after, applies on confirm, and can be undone', async () => {
  const t = await start();
  try {
    await openPanel(t);
    await say(t, '把主号的刷步任务 8 点半改成 10 点');
    await until(() => lastPlan(t), 'the change plan');
    assert.match(lastPlan(t).textContent, /修改计划/);
    assert.equal(lastPlan(t).querySelector('[data-field=times] b').textContent, '10:00');
    assert.match(lastPlan(t).textContent, /12:39 \/ 22:49 保持不变/);
    assert.match(lastPlan(t).textContent, /可撤销/);
    assert.equal(t.saved(), null);
    await confirm(t, '保存修改');
    assert.equal(lastPlan(t).dataset.phase, 'succeeded');
    assert.deepEqual(t.saved()[0].schedule.times, ['10:00', '12:39', '22:49']);
    assert.match(text(t, '.agent-result-card'), /修改结果/);
    await t.click('撤销这次修改');
    await until(() => cards(t, '.agent-plan-card').length === 2, 'the undo plan');
    assert.equal(lastPlan(t).querySelector('[data-field=times] b').textContent, '08:30');
    await confirm(t, '确认撤销');
    assert.deepEqual(t.saved()[0].schedule.times, ['08:30', '12:39', '22:49']);
    // 配置切换：预览变更、确认，再切回去
    await say(t, '把晚间刷步切到云端执行');
    await until(() => cards(t, '.agent-plan-card').length === 3, 'the cloud plan');
    assert.match(lastPlan(t).textContent, /执行位置本机云端/);
    assert.match(lastPlan(t).textContent, /暂停/);
    assert.equal(t.saved().find(task => task.name === '晚间刷步').cloud, false);
    await confirm(t, '保存修改');
    assert.equal(t.saved().find(task => task.name === '晚间刷步').cloud, true);
    assert.equal(t.saved().find(task => task.name === '晚间刷步').enabled, false);
    await say(t, '把晚间刷步切回本机执行');
    await until(() => cards(t, '.agent-plan-card').length === 4, 'the switch back');
    await confirm(t, '保存修改');
    assert.equal(t.saved().find(task => task.name === '晚间刷步').cloud, false);
  } finally { t.close(); }
});

test('a correction keeps the chosen slot, weekdays and plan id until confirmed once', async () => {
  const t = await start();
  try {
    await openPanel(t);
    await say(t, '改成晚上八点，周末不跑');
    assert.equal(lastPlan(t), undefined);
    cards(t, '.agent-task-row').find(row => row.textContent.includes('主号')).click();
    await until(() => cards(t, '.yue-choices button').length === 3, 'a choice of time');
    await say(t, '22:49');
    const id = lastPlan(t).dataset.id;
    assert.match(lastPlan(t).textContent, /20:00/);
    await say(t, '还是八点半吧');
    assert.equal(lastPlan(t).dataset.id, id);
    assert.equal(cards(t, '.yue-plan').length, 1);
    assert.match(lastPlan(t).textContent, /20:30/);
    assert.match(lastPlan(t).textContent, /工作日/);
    await say(t, '谢谢');
    assert.equal(lastPlan(t).dataset.phase, 'open');
    assert.equal(t.saved(), null);
    const save = lastPlan(t).querySelector('.btn-primary');
    save.click(); save.click(); await pause(30);
    assert.equal(lastPlan(t).dataset.phase, 'running');
    t.d.querySelector('[aria-label="关闭盒仔玥玥"]').click(); await pause(40);
    assert.ok(!panel(t));
    await until(() => t.saved(), 'the save to finish while collapsed');
    await openPanel(t);
    await until(() => lastPlan(t).dataset.phase === 'succeeded', 'a single verified receipt');
    assert.deepEqual(t.saved()[0].schedule, { times: ['08:30', '12:39', '20:30'], weekdays: [1,2,3,4,5], jitter_mins: 10 });
    assert.equal(cards(t, '.yue-plan').length, 1);
  } finally { t.close(); }
});

test('restoring the original slot clears the obsolete draft', async () => {
  const t = await start();
  try {
    await openPanel(t);
    await say(t, '把主号的 08:30 改成 10:00');
    await say(t, '还是 08:30');
    assert.match(reply(t), /无需保存/);
    assert.equal(cards(t, '.yue-plan .btn-primary').length, 0);
    assert.equal(t.saved(), null);
  } finally { t.close(); }
});

for (const scenario of ['failure', 'unknown']) test('update receipt separates non-writes from unverified writes: ' + scenario, async () => {
  const t = await start();
  try {
    await openPanel(t);
    t.d.querySelector('[aria-label="更多选项"]').click(); await pause(25);
    await t.change(t.d.querySelector('.yue-options select'), scenario);
    await say(t, '把主号的 08:30 改成 10:00');
    await confirm(t, '保存修改');
    assert.equal(lastPlan(t).dataset.phase, scenario === 'failure' ? 'failed' : 'uncertain');
    assert.match(lastPlan(t).textContent, scenario === 'failure' ? /原计划没有改变/ : /结果待核对/);
    assert.doesNotMatch(lastPlan(t).textContent, /已核对|撤销这次修改|保存修改/);
    assert.equal(t.saved()?.[0].schedule.times[0], scenario === 'failure' ? undefined : '10:00');
    assert.equal(petState(t)[0], 'concern');
  } finally { t.close(); }
});

test('composition and Shift+Enter do not send, stopping preserves the next draft', async () => {
  const t = await start();
  try {
    await openPanel(t);
    const w = t.dom.window, input = askInput(t);
    const enter = props => input.dispatchEvent(new w.KeyboardEvent('keydown', { key: 'Enter', bubbles: true, ...props }));
    await t.input(input, '今天还有什么？');
    input.dispatchEvent(new w.CompositionEvent('compositionstart', { bubbles: true }));
    enter();
    input.dispatchEvent(new w.CompositionEvent('compositionend', { bubbles: true }));
    enter({ shiftKey: true }); await pause(30);
    assert.equal(cards(t, '.agent-turn').length, 0);
    enter(); await pause(30);
    await t.input(input, '先写下一条');
    t.d.querySelector('[aria-label="停下这一轮"]').click();
    await until(() => reply(t).includes('已停止'), 'cancellation');
    assert.equal(input.value, '先写下一条');
    assert.equal(cards(t, '.agent-turn').length, 1);
    assert.equal(cards(t, '.agent-result-card').length, 0);
  } finally { t.close(); }
});

test('escape closes the conversation and gives focus back to the character', async () => {
  const t = await start();
  try {
    // 像键盘用户那样：焦点在角色上，按回车打开
    stage(t).focus(); stage(t).click();
    await until(() => panel(t), 'the conversation to open');
    assert.ok(t.d.activeElement === askInput(t));
    t.d.defaultView.dispatchEvent(new t.dom.window.KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    await until(() => panel(t) === null, 'the conversation to close');
    // 比较结果是布尔值：让断言去打印两个 DOM 元素会把整页内容都摊开
    assert.ok(t.d.activeElement === stage(t), 'focus returns to where it came from');
    assert.equal(petState(t)[1], 'bye', 'the goodbye replaces the greeting that was still playing');
  } finally { t.close(); }
});

test('a create request that happens to contain the word execute is not treated as run-now', async () => {
  const t = await start();
  try {
    await openPanel(t);
    await say(t, '创建一个每天 9 点执行的任务，给主账号刷步');
    await until(() => lastPlan(t), 'the plan card');
    assert.equal(lastPlan(t).getAttribute('data-tool'), 'task.create');
    assert.match(lastPlan(t).textContent, /确认并启用/);
  } finally { t.close(); }
});

test('the conversation survives closing the panel and closing plays goodbye', async () => {
  const t = await start();
  try {
    await openPanel(t);
    await openPrompt(t, '查看今天的安排');
    await until(() => cards(t, '.agent-task-row').length === 3, 'the schedule');
    t.d.querySelector('[aria-label="关闭盒仔玥玥"]').click(); await pause(40);
    assert.ok(panel(t) === null);
    assert.equal(petState(t)[1], 'bye');
    await openPanel(t);
    assert.equal(t.d.querySelectorAll('.agent-turn').length, 1);
    assert.match(text(t, '.agent-body'), /看看今天的执行安排/);
    assert.ok(t.d.querySelector('.agent-welcome') === null);
  } finally { t.close(); }
});

// ---------- 原有界面：真实组件、新建弹窗、编辑抽屉 ----------

test('real app shell and create modal retain current component structure', async () => {
  const t = await start();
  try {
    assert.equal(t.d.querySelectorAll('.task-head').length, 4);
    assert.deepEqual([...t.d.querySelectorAll('.sidebar-nav[aria-label="主导航"] button span')].map(b => b.textContent.trim()), ['计划','账号','执行日志','云端']);
    assert.ok(t.d.querySelector('.sidebar-bottom button[aria-label="设置"]'));
    assert.equal(t.d.querySelectorAll('#view-plan .upgrade-summary').length, 0);
    assert.equal(t.d.querySelector('.task-filter button[aria-pressed="true"]').getAttribute('data-count'), '4');
    assert.equal(t.d.querySelector('.task-filter button.has-attention'), null);
    assert.ok(t.d.querySelector('.schedule-board .day-plot'));
    await t.click('新建任务');
    assert.equal(t.d.querySelectorAll('.create-types button').length, 4);
    await t.click('批量编辑');
    assert.ok(t.d.querySelector('.create-card .create-time textarea'));
    t.d.querySelector('.create-card button[aria-label="关闭"]').click(); await pause(25);
    assert.ok(t.d.querySelector('.create-card') === null);
    assert.ok(t.d.querySelector('.prototype-confirm') === null);
  } finally { t.close(); }
});

test('plan proposal consolidates nearby timeline times while preserving brand and task actions', async () => {
  const t = await start(null, { plan: true });
  try {
    const markers = [...t.d.querySelectorAll('.day-slot-branded')];
    assert.equal(markers.length, 5, 'nearby scheduled times share one readable marker');
    assert.equal(t.d.querySelectorAll('.day-slot-brand').length, markers.length, 'each time group uses one logo and a count');
    assert.equal(t.d.querySelector('.day-plot-brands')?.getAttribute('aria-label'), '今日计划时点，不含随机延迟和重试');
    const nearbyTimes = markers.find(marker => marker.getAttribute('aria-label')?.startsWith('08:00–08:30'));
    assert.ok(nearbyTimes, 'the grouped marker explains its represented time range');
    assert.equal(nearbyTimes.querySelectorAll('.day-slot-brand').length, 1);
    const busyWindow = markers.find(marker => marker.getAttribute('aria-label')?.startsWith('09:00，'));
    assert.ok(busyWindow);
    assert.equal(busyWindow.querySelectorAll('.day-slot-brand').length, 1);
    assert.equal(busyWindow.querySelector('.day-slot-more')?.textContent, '+3');
    nearbyTimes.click(); await pause(50);
    assert.equal(t.d.querySelector('.plan-drawer h2')?.textContent, '今日时间表');
    assert.equal(t.d.querySelectorAll('.plan-drawer .agenda-row').length, 4);
    await t.click('显示全天计划');
    assert.equal(t.d.querySelectorAll('.plan-drawer .agenda-row').length, 15);
    t.d.querySelector('.plan-drawer button[aria-label="关闭"]').click(); await pause(30);
    const single = markers.find(marker => marker.getAttribute('aria-label')?.startsWith('06:30'));
    assert.ok(single);
    single.click(); await pause(50);
    assert.ok(t.d.querySelector('.drawer-name'), 'a single software task still opens its editor');
  } finally { t.close(); }
});

test('upgrade destinations, settings feedback and demo admin flows are reachable', async () => {
  const t = await start();
  try {
    await t.click('会员');
    assert.equal(t.d.querySelector('.upgrade-head'), null, 'top-level pages should open directly on their content');
    assert.match(t.d.querySelector('.upgrade-member h2').textContent, /免费版/);
    await t.click('套餐比较');
    assert.match(t.d.querySelector('.upgrade-panel').textContent, /本地任务/);
    await t.click('管理');
    assert.equal(t.d.querySelector('.upgrade-head'), null);
    assert.ok(t.d.querySelector('.upgrade-tabs button[aria-pressed="true"]'));
    await t.click('订单与资金');
    await t.click('演示确认核对');
    assert.match(t.d.querySelector('.prototype-toast').textContent, /演示核对已完成/);
    await t.click('设置');
    assert.equal(t.d.querySelector('.upgrade-head'), null, 'settings categories should show their content without a duplicate page header');
    assert.equal(t.d.querySelector('.topbar-kicker'), null, 'settings mode hides the redundant shell page title');
    assert.equal(t.d.querySelector('.sidebar-nav[aria-label="主导航"]'), null, 'settings mode replaces the workspace navigation');
    assert.equal(t.d.querySelectorAll('.settings-directory-item').length, 5);
    assert.ok(t.d.querySelector('[aria-label="返回工作区"]'));
    assert.equal(t.d.querySelector('.settings-content').getAttribute('aria-label'), '应用与外观');
    const reduce = t.d.querySelector('[aria-label="减少动画"]');
    assert.equal(reduce.getAttribute('aria-checked'), 'false');
    reduce.click(); await pause(35);
    assert.equal(reduce.getAttribute('aria-checked'), 'true');
    assert.equal(t.d.documentElement.dataset.reduceMotion, 'true');
    assert.match(t.d.querySelector('.upgrade-saved').textContent, /已保存/);
    t.d.querySelector('.settings-directory button[aria-label="任务执行"]').click(); await pause(25);
    assert.equal(t.d.querySelector('.settings-content').getAttribute('aria-label'), '任务执行');
    assert.ok(t.d.querySelector('[aria-label="账号执行间隔"]'));
    const settingsSearch = t.d.querySelector('[aria-label="搜索设置"]');
    await t.input(settingsSearch, '免打扰');
    assert.equal(t.d.querySelectorAll('.settings-search-result').length, 1);
    t.d.querySelector('[aria-label="搜索结果：免打扰时段"]').click(); await pause(25);
    assert.equal(t.d.querySelector('.settings-content').getAttribute('aria-label'), '盒仔玥玥');
    assert.ok(t.d.querySelector('[data-setting-id="quiet"]'));
    assert.equal(t.d.activeElement?.dataset.settingId, 'quiet', 'search moves keyboard focus to the matching setting');
    assert.equal(t.d.querySelector('[data-setting-id="quiet"]').dataset.located, 'true');
    t.d.querySelector('.sidebar-collapse').click(); await pause(25);
    assert.ok(t.d.querySelector('.settings-search-collapsed'));
    t.d.querySelector('.settings-search-collapsed').click(); await pause(25);
    assert.ok(t.d.querySelector('.settings-search input'), 'collapsed settings search expands the directory');
    await t.input(t.d.querySelector('.settings-search input'), '不存在的设置');
    assert.ok(t.d.querySelector('.settings-search-empty'));
    await t.click('返回工作区');
    assert.equal(t.d.querySelector('.upgrade-tabs button[aria-pressed="true"]')?.textContent, '订单与资金', 'return restores the workspace page and section that were open before Settings');
    t.d.querySelector('.sidebar-nav[aria-label="主导航"] button[aria-label="云端"]').click(); await pause(30);
    assert.equal(t.d.querySelector('.upgrade-head'), null);
    assert.ok(t.d.querySelector('.upgrade-connection'), 'cloud page starts with its connection content');
    await t.click('任务', t.d.querySelector('.upgrade-tabs'));
    assert.match(t.d.querySelector('.upgrade-page').textContent, /AgentRouter 云端入口保持隐藏/);
  } finally { t.close(); }
});

test('sidebar shell collapse, theme and macOS window controls remain interactive', async () => {
  const t = await start();
  try {
    const sidebarToggle = t.d.querySelector('.shell-topbar-left .sidebar-collapse');
    assert.ok(sidebarToggle, 'sidebar toggle belongs in the main title bar like CC Bridge');
    assert.equal(t.d.querySelector('.sidebar-brand .sidebar-collapse'), null, 'brand icon must not share the toggle hit area');
    const themeToggle = t.d.querySelector('.shell-theme-toggle');
    assert.ok(themeToggle, 'theme quick toggle belongs in the title bar');
    assert.equal(t.d.querySelector('.sidebar-theme'), null);
    assert.equal(themeToggle.getAttribute('aria-label'), '切换深色');
    themeToggle.click(); await pause(25);
    assert.equal(t.d.documentElement.dataset.theme, 'dark');
    assert.equal(themeToggle.getAttribute('aria-label'), '切换浅色');
    themeToggle.click(); await pause(25);
    assert.equal(t.d.documentElement.dataset.theme, 'light');

    const updateSlot = t.d.querySelector('.update-slot');
    assert.ok(updateSlot, 'update entry stays beside Settings');
    assert.ok(updateSlot.classList.contains('sidebar-update-badge'));
    assert.ok(updateSlot.previousElementSibling?.classList.contains('sidebar-settings-row'));
    assert.ok(updateSlot.previousElementSibling?.querySelector('.sidebar-settings-link'));
    assert.equal(updateSlot.getAttribute('aria-label'), '发现新版本，查看更新');
    updateSlot.click(); await pause(25);
    assert.equal(updateSlot.getAttribute('aria-label'), '更新下载中，查看进度');
    updateSlot.click(); await pause(25);
    assert.equal(updateSlot.getAttribute('aria-label'), '更新已就绪，查看详情');
    updateSlot.click(); await pause(25);
    assert.equal(updateSlot.getAttribute('aria-label'), '检查软件更新');

    sidebarToggle.click(); await pause(25);
    assert.ok(t.d.querySelector('.app').classList.contains('sidebar-collapsed'));
    assert.equal(sidebarToggle.getAttribute('aria-label'), '展开侧边栏');
    assert.equal(sidebarToggle.getAttribute('aria-expanded'), 'false');
    assert.equal(t.d.querySelector('.app').dataset.platform, 'windows');
    assert.ok(t.d.querySelector('.sidebar-settings-row .sidebar-settings-link'));
    assert.ok(t.d.querySelector('.sidebar-update-badge'));
    t.d.querySelector('[aria-label="切换 macOS 窗口预览"]').click(); await pause(25);
    assert.equal(t.d.querySelector('.app').dataset.platform, 'mac');
    assert.equal(t.d.querySelectorAll('.mac-traffic button').length, 3);
    const styles = readFileSync(new URL('preview.css', import.meta.url), 'utf8');
    assert.ok(styles.includes('.window-chrome-mac .mac-traffic { position:fixed; top:19px; left:14px; z-index:50; }'));
    assert.equal(t.d.querySelectorAll('.sidebar-collapsed .mac-traffic button').length, 3);
    t.d.querySelector('.sidebar-collapse').click(); await pause(25);
    assert.ok(t.d.querySelector('.sidebar-expanded .sidebar-brand'));
    t.d.querySelector('.traffic-zoom').click(); await pause(25);
    assert.equal(t.d.querySelector('.app').dataset.windowMode, 'zoomed');
    t.d.querySelector('.mac-fullscreen').click(); await pause(25);
    assert.equal(t.d.querySelector('.app').dataset.windowMode, 'fullscreen');
    t.d.querySelector('.sidebar-ai').click(); await until(() => panel(t), 'sidebar AI entry to open conversation');
  } finally { t.close(); }
});

test('create saves selected accounts and schedule, closes and provides feedback', async () => {
  const t = await start();
  try {
    await t.click('新建任务');
    t.d.querySelector('.account-pick input').click(); await pause(20);
    t.d.querySelector('.create-advanced').click(); await pause(25);
    await t.input(t.d.querySelector('.create-name input'), '新增演示计划');
    await t.click('返回任务');
    await t.click('批量编辑');
    await t.input(t.d.querySelector('.create-time textarea'), '10:15 21:30');
    await t.click('创建任务'); await pause(450);
    assert.ok(t.d.querySelector('.create-card') === null);
    assert.match(t.d.querySelector('.prototype-toast').textContent, /已创建 1 项/);
    const task = t.saved().at(-1);
    assert.equal(task.name, '新增演示计划'); assert.equal(task.account_id, 'acc-1');
    assert.deepEqual(task.schedule.times, ['10:15', '21:30']);
    assert.ok(!JSON.stringify(t.saved()).includes('password'));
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
    assert.ok(t.d.querySelector('.plan-drawer') === null);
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
    await t.click('新建任务');
    t.d.querySelector('.create-advanced').click(); await pause(25);
    await t.input(t.d.querySelector('.create-name input'), '保留新建草稿');
    t.d.querySelector('.create-card button[aria-label="关闭"]').click(); await pause(25);
    assert.ok(t.d.querySelector('.task-unsaved-dialog'));
    await t.click('继续编辑'); assert.equal(t.d.querySelector('.create-name input').value, '保留新建草稿');
    t.d.querySelector('.create-card button[aria-label="关闭"]').click(); await pause(25);
    await t.click('放弃创建'); assert.ok(t.d.querySelector('.create-card') === null);
    assert.equal(t.d.querySelectorAll('.task-head').length, 4);
  } finally { t.close(); }
});

test('search, paused filter, theme and log navigation remain interactive', async () => {
  const t = await start();
  try {
    await t.click('已暂停', t.d.querySelector('.task-filter')); assert.equal(t.d.querySelectorAll('.task-head').length, 1);
    await t.click('全部', t.d.querySelector('.task-filter'));
    await t.input(t.d.querySelector('.task-search input'), '备用号'); assert.equal(t.d.querySelectorAll('.task-head').length, 1);
    t.d.querySelector('.shell-theme-toggle').click(); await pause(25); assert.equal(t.d.documentElement.dataset.theme, 'dark');
    await t.click('执行', t.d.querySelector('.task-actions')); await pause(900);
    await t.click('执行日志', t.d.querySelector('nav')); assert.match(t.d.querySelector('#view-logs').textContent, /每日刷步 · 备用号/);
  } finally { t.close(); }
});

test('save and close commits once and returns to the list', async () => {
  const t = await start();
  try {
    await t.click('每日刷步 · 主号'); await t.input(t.d.querySelector('.drawer-name'), '保存并关闭演示');
    await t.click('取消'); await t.click('保存并关闭'); await pause(450);
    assert.ok(t.d.querySelector('.plan-drawer') === null);
    assert.equal(t.saved()[0].name, '保存并关闭演示');
    assert.match(t.d.querySelector('.prototype-toast').textContent, /已保存/);
  } finally { t.close(); }
});

test('run all produces one demo record per enabled local task', async () => {
  const t = await start();
  try {
    await t.click('执行本机任务'); await pause(2600);
    await t.click('执行日志', t.d.querySelector('nav'));
    const view = t.d.querySelector('#view-logs').textContent;
    assert.match(view, /每日刷步 · 主号/);
    assert.match(view, /每日刷步 · 备用号/);
    assert.match(view, /AgentRouter · 每日核验/);
    assert.ok(!view.includes('晚间刷步'));
  } finally { t.close(); }
});

test('leaving the character cancels the pending greeting', async () => {
  const t = await start();
  try {
    stage(t).dispatchEvent(new t.dom.window.MouseEvent('mouseover', { bubbles: true }));
    await pause(40);
    assert.equal(petState(t)[1], 'look');
    stage(t).dispatchEvent(new t.dom.window.MouseEvent('mouseout', { bubbles: true, relatedTarget: t.d.body }));
    await pause(3100);
    assert.equal(petState(t)[1], 'idle');
  } finally { t.close(); }
});

test('input pauses quietly and quiet companion mode persists', async () => {
  const t = await start();
  try {
    await openPanel(t);
    const field = askInput(t);
    await t.input(field, '我还在想');
    assert.match(t.d.querySelector('.agent-input-presence').textContent, /慢慢说/);
    await until(() => /写好后/.test(t.d.querySelector('.agent-input-presence').textContent), 'input to settle without submitting');
    assert.equal(t.d.querySelectorAll('.agent-message-user').length, 0);
    assert.equal(petState(t)[0], 'idle');
    t.d.querySelector('[aria-label="更多选项"]').click(); await pause(25);
    const mode = t.d.querySelector('button[aria-label="安静陪伴"]');
    mode.click(); await pause(30);
    assert.equal(mode.getAttribute('aria-pressed'), 'true');
    assert.equal(JSON.parse(t.dom.window.localStorage.getItem('timerbox.agent.local-preferences.v1')).companionMode, 'quiet');
    mode.click(); await pause(30);
    assert.equal(mode.getAttribute('aria-pressed'), 'false');
  } finally { t.close(); }
});
