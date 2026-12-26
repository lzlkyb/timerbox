import assert from 'node:assert/strict';
import test from 'node:test';
import { PET_STATE_MIN_MS, PET_EXTRA_CLIP } from '../../src/api/agent.ts';
import {
  PET_FLASH_MS, pickIdleCue, cueGapAt, dueOf, initialPet, reducePet, visualOf, PET_CUE_GAP_MS, PET_SLEEP_AFTER_MS,
} from './petState.ts';

import { clipForSheets } from '../../src/agent/petClipLogic.ts';

const T0 = 1_000_000;
/** 从初始状态连着派发一串事件，`now` 逐条给出 */
function run(events, start = T0) {
  let m = initialPet(start);
  let now = start;
  for (const [type, arg, at] of events) {
    now = at ?? now;
    m = type === 'result' ? reducePet(m, { type, ok: arg, now })
      : type === 'cue' || type === 'greet' ? reducePet(m, { type, [type === 'cue' ? 'cue' : 'greeting']: arg, now })
        : type === 'activity' || type === 'tick' ? reducePet(m, { type, now })
          : reducePet(m, { type, [type === 'panel' ? 'open' : 'state']: arg, now });
  }
  return { m, now };
}
const shown = (events, at) => { const { m, now } = run(events); return visualOf(m, at ?? now); };

test('starts idle, and a greeting only plays when nothing else is going on', () => {
  assert.deepEqual(shown([]), { state: 'idle', cue: null, reaction: null });
  assert.deepEqual(shown([['greet', 'greet']]), { state: 'idle', cue: 'greet', reaction: null });
  // 招呼播到一半不再重来
  const half = [['greet', 'greet'], ['greet', 'greet', T0 + 300]];
  assert.deepEqual(shown(half, T0 + 400), { state: 'idle', cue: 'greet', reaction: null });
  assert.deepEqual(shown(half, T0 + PET_FLASH_MS.greet + 60), { state: 'idle', cue: null, reaction: null });
  // 忙碌时不招呼
  assert.equal(shown([['enter', 'thinking'], ['greet', 'greet']]).cue, null);
  assert.equal(shown([['panel', true], ['greet', 'greet']]).cue, null);
});

test('business states end on their own event and the highest priority one is shown', () => {
  assert.equal(shown([['enter', 'listening']]).state, 'listening');
  assert.equal(shown([['enter', 'listening'], ['enter', 'thinking']]).state, 'thinking');
  assert.equal(shown([['enter', 'listening'], ['enter', 'thinking'], ['enter', 'waitConfirm']]).state, 'waitConfirm');
  // 等待确认结束后回到还没结束的思考
  assert.equal(shown([['enter', 'listening'], ['enter', 'thinking'], ['enter', 'waitConfirm'], ['leave', 'waitConfirm']]).state, 'thinking');
  assert.equal(shown([['enter', 'listening'], ['enter', 'thinking'], ['leave', 'thinking'], ['leave', 'listening']]).state, 'idle');
  // 重复进入不叠加，离开一次就干净
  assert.equal(shown([['enter', 'thinking'], ['enter', 'thinking'], ['leave', 'thinking']]).state, 'idle');
  assert.equal(shown([['enter', 'concern']]).state, 'concern');
  assert.equal(shown([['enter', 'executing'], ['enter', 'concern']]).state, 'concern');
});

test('success comes only from a verified result, plays once and then returns to idle', () => {
  // 不能靠 enter 进入成功
  assert.equal(shown([['enter', 'success']]).state, 'idle');
  const done = [['result', true, T0]];
  assert.deepEqual(shown(done, T0 + 10), { state: 'success', cue: null, reaction: null });
  assert.equal(shown(done, T0 + PET_STATE_MIN_MS.success).state, 'idle');
  assert.equal(shown([['result', false]]).state, 'concern');
  // 正在思考时结果先不给庆祝，思考结束后如果还在时长内才播
  const busy = [['result', true], ['enter', 'thinking', T0 + 100]];
  assert.equal(shown(busy, T0 + 200).state, 'thinking');
  const freed = [...busy, ['leave', 'thinking', T0 + 1600]];
  assert.equal(shown(freed, T0 + 1700).state, 'success');
  assert.equal(shown(freed, T0 + PET_STATE_MIN_MS.success).state, 'idle');
});

test('a flash that is hidden by a higher state still expires on time', () => {
  const { m, now } = run([['result', true], ['enter', 'thinking', T0 + 100]]);
  const after = reducePet(m, { type: 'tick', now: now + PET_STATE_MIN_MS.success });
  assert.equal(after.flash, null);
  assert.equal(visualOf(reducePet(after, { type: 'leave', state: 'thinking', now }), now).state, 'idle');
});

test('busy states and an open panel block sleep and idle cues', () => {
  const late = T0 + PET_SLEEP_AFTER_MS * 2;
  for (const busy of [['enter', 'thinking'], ['enter', 'waitConfirm'], ['enter', 'executing'], ['enter', 'listening'], ['enter', 'concern'], ['panel', true]]) {
    const { m } = run([busy, ['tick', undefined, late]]);
    assert.equal(m.sleeping, false, String(busy));
    assert.equal(visualOf(m, late).cue, null);
    assert.equal(m.cuePending, false);
    assert.equal(shown([busy, ['cue', 'roll', late]]).cue, null, String(busy));
    assert.equal(dueOf(m), null, String(busy));
  }
});

test('sleeps after five quiet minutes and wakes with a stretch on any activity', () => {
  const { m } = run([['tick', undefined, T0 + PET_SLEEP_AFTER_MS - 1]]);
  assert.equal(m.sleeping, false);
  const slept = run([['tick', undefined, T0 + PET_SLEEP_AFTER_MS]]).m;
  assert.equal(visualOf(slept, T0 + PET_SLEEP_AFTER_MS).state, 'sleep');
  assert.equal(dueOf(slept), null);
  const wake = reducePet(slept, { type: 'activity', now: T0 + PET_SLEEP_AFTER_MS + 5000 });
  assert.equal(visualOf(wake, T0 + PET_SLEEP_AFTER_MS + 5000).state, 'wake');
  assert.equal(wake.sleeping, false);
  assert.equal(visualOf(reducePet(wake, { type: 'tick', now: T0 + PET_SLEEP_AFTER_MS + 5000 + PET_STATE_MIN_MS.wake }), T0 + 1).state, 'idle');
  // 交互会重新计时，不会刚醒又睡
  assert.equal(dueOf(wake), T0 + PET_SLEEP_AFTER_MS + 5000 + PET_STATE_MIN_MS.wake);
  assert.equal(dueOf(reducePet(wake, { type: 'tick', now: T0 + PET_SLEEP_AFTER_MS + 5000 + PET_STATE_MIN_MS.wake })), T0 + PET_SLEEP_AFTER_MS + 5000 + cueGapAt(T0 + PET_SLEEP_AFTER_MS + 5000));
  // 业务事件同样把人叫醒
  const wokenByWork = run([['tick', undefined, T0 + PET_SLEEP_AFTER_MS], ['enter', 'thinking', T0 + PET_SLEEP_AFTER_MS + 10]]).m;
  assert.equal(wokenByWork.sleeping, false);
  assert.equal(visualOf(wokenByWork, T0 + PET_SLEEP_AFTER_MS + 10).state, 'thinking');
});

test('an idle cue is scheduled by tick, chosen by the caller, and yields to any business state', () => {
  let m = initialPet(T0);
  const first = T0 + PET_CUE_GAP_MS[1];
  assert.equal(dueOf(m), first);
  m = reducePet(m, { type: 'tick', now: first });
  assert.equal(m.cuePending, true);
  assert.equal(dueOf(m), m.nextCueAt, 'waiting for the caller does not leave a past due time');
  m = reducePet(m, { type: 'cue', cue: 'roll', now: first + 20 });
  assert.equal(m.cuePending, false);
  assert.deepEqual(visualOf(m, first + 30), { state: 'idle', cue: 'roll', reaction: null });
  assert.equal(dueOf(m), first + 20 + PET_FLASH_MS.roll);
  const look = reducePet(initialPet(T0), { type: 'cue', cue: 'look', now: first });
  assert.deepEqual(visualOf(look, first + 10), { state: 'idle', cue: 'look', reaction: null });
  // 彩蛋播到一半来了业务：业务先显示
  assert.equal(visualOf(reducePet(m, { type: 'enter', state: 'thinking', now: first + 900 }), first + 950).state, 'thinking');
  // 彩蛋结束后不会立刻再来一个
  const settled = reducePet(m, { type: 'tick', now: first + 20 + PET_FLASH_MS.roll });
  assert.equal(visualOf(settled, first + 20 + PET_FLASH_MS.roll).cue, null);
  assert.equal(settled.cuePending, false);
  assert.equal(dueOf(settled), Math.min(m.nextCueAt, settled.quietSince + 60000, T0 + PET_SLEEP_AFTER_MS));
  // 用户操作之后重新等一段
  const touched = reducePet(settled, { type: 'activity', now: first + PET_FLASH_MS.roll + 1000 });
  assert.equal(dueOf(touched), first + PET_FLASH_MS.roll + 1000 + cueGapAt(first + PET_FLASH_MS.roll + 1000));
  // 间隔落在区间里，而且每次不一样：不按固定节拍
  const gaps = new Set(Array.from({ length: 120 }, (_, i) => cueGapAt(T0 + i * 1000)));
  assert.ok(gaps.size > 20, `间隔太整齐：只有 ${gaps.size} 种`);
  for (const gap of gaps) assert.ok(gap >= PET_CUE_GAP_MS[0] && gap < PET_CUE_GAP_MS[1], String(gap));
});

test('a goodbye replaces a greeting or idle cue that is still playing, but never a business flash', () => {
  // 打开面板后不到一秒就关掉：开场的招呼还没播完，告别照播
  const quick = run([['greet', 'greet'], ['panel', true, T0 + 400], ['panel', false, T0 + 500], ['greet', 'bye', T0 + 500]]).m;
  assert.deepEqual(visualOf(quick, T0 + 520), { state: 'idle', cue: 'bye', reaction: null });
  // 彩蛋播到一半来打招呼：招呼先播
  const cue = run([['cue', 'roll', T0], ['greet', 'greet', T0 + 300]]).m;
  assert.deepEqual(visualOf(cue, T0 + 320), { state: 'idle', cue: 'greet', reaction: null });
  // 唤醒、庆祝这类业务动作不被打断
  const woken = run([['tick', undefined, T0 + PET_SLEEP_AFTER_MS], ['activity', undefined, T0 + PET_SLEEP_AFTER_MS + 10], ['greet', 'greet', T0 + PET_SLEEP_AFTER_MS + 20]]).m;
  assert.equal(visualOf(woken, T0 + PET_SLEEP_AFTER_MS + 30).state, 'wake');
});

test('closing the panel lets a goodbye play, and the machine stays idle afterwards', () => {
  const closed = run([['panel', true], ['panel', false, T0 + 50], ['greet', 'bye', T0 + 50]]).m;
  assert.deepEqual(visualOf(closed, T0 + 60), { state: 'idle', cue: 'bye', reaction: null });
  assert.deepEqual(visualOf(closed, T0 + PET_FLASH_MS.greet + 60), { state: 'idle', cue: null, reaction: null });
});

test('every one-shot deadline covers playback plus a settling hold', () => {
  for (const [cue, spec] of Object.entries(PET_EXTRA_CLIP)) {
    const clip = clipForSheets({}, 'idle', cue);
    assert.ok(PET_FLASH_MS[cue] >= clip.duration * 1000 * (spec.loop ? 2 : 1) + 190, cue);
    const m = reducePet(initialPet(T0), { type: 'cue', cue, now: T0 });
    assert.equal(visualOf(m, T0 + PET_FLASH_MS[cue] - 1).cue, cue);
    assert.equal(visualOf(m, T0 + PET_FLASH_MS[cue]).cue, null);
  }
  for (const state of Object.keys(PET_STATE_MIN_MS)) {
    assert.ok(PET_STATE_MIN_MS[state] >= clipForSheets({}, state).duration * 1000 + 190, state);
  }
});

test('idle choices avoid immediate repeats and greetings have a cooldown', () => {
  const cues = Object.keys(PET_EXTRA_CLIP).filter(cue => !['greet','bye','standUp','yawn','rubEyes'].includes(cue));
  for (const previous of cues) {
    const choices = new Set(Array.from({ length: 100 }, (_, i) => pickIdleCue(previous, i / 100)));
    assert.equal(choices.has(previous), false);
    assert.ok([...choices].every(cue => cues.includes(cue)));
    assert.equal(choices.size, cues.length - 1);
  }
  let m = reducePet(initialPet(T0), { type: 'greet', greeting: 'greet', now: T0 });
  m = reducePet(m, { type: 'tick', now: T0 + PET_FLASH_MS.greet });
  assert.equal(reducePet(m, { type: 'greet', greeting: 'greet', now: T0 + 6000 }).flash, null);
  assert.equal(reducePet(m, { type: 'greet', greeting: 'greet', now: T0 + 12000 }).flash.clip, 'greet');
  assert.equal(reducePet(m, { type: 'greet', greeting: 'bye', now: T0 + 6000 }).flash.clip, 'bye');
});

test('verified result leaves a short mood without replaying celebration, including in an open panel', () => {
  let m = reducePet(initialPet(T0), { type: 'panel', open: true, now: T0 });
  m = reducePet(m, { type: 'result', ok: true, now: T0 });
  m = reducePet(m, { type: 'tick', now: T0 + PET_STATE_MIN_MS.success });
  assert.equal(m.mood, 'success');
  assert.equal(visualOf(m, T0 + PET_STATE_MIN_MS.success).state, 'idle');
  assert.equal(dueOf(m), T0 + 12000);
  m = reducePet(m, { type: 'tick', now: T0 + 12000 });
  assert.equal(m.mood, null);
  assert.equal(dueOf(m), null);
});
