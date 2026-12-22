/**
 * 设计稿用的内存运行时。方法与真实应用的 `AgentRuntimeClient` 一致，下一轮换成 Tauri 调用即可。
 *
 * 意图路由和字段解析跟桌面端的本地规则（src-tauri/src/agent/local_rules.rs）是同一套：
 * 立即执行 → 看记录 → 修改 → 创建 → 查安排。写操作一律先出计划，确认后才执行，执行后回读核对；
 * 核对不上报「不确定」，不自动重试。
 *
 * 设计稿多演示两个真实运行时这一轮还没注册的写操作（task.run、task.update），
 * 只为把「预览变更、确认、成功和撤销」的流程走通。
 */
import { maskUser, type Account, type RunRecord, type TaskConfig } from '../../src/api';
import type { AgentChange, AgentPage, AgentPlan, AgentResultCard, AgentResultRow, AgentStep, AgentTurn, TaskCreateArgs, TaskEditValues, TaskUpdateArgs, TaskRunArgs } from '../../src/api/agent';

export type TaskPatch = { name?: string; times?: string[]; weekdays?: number[]; jitterMins?: number; accountRefs?: string[]; cloud?: boolean };
/** 设计稿额外演示的写操作计划。`forcedFail` 用来演示执行失败 */
type DemoRunPlan = Omit<AgentPlan, 'tool' | 'args'> & { tool: 'task.run'; args: TaskRunArgs & { forcedFail?: boolean } };
type DemoUpdatePlan = Omit<AgentPlan, 'tool' | 'args'> & { tool: 'task.update'; args: TaskUpdateArgs & { patch: TaskPatch } };
export type DemoPlan = DemoRunPlan | DemoUpdatePlan;
type CreatePlan = Omit<AgentPlan, 'tool' | 'args'> & { tool: 'task.create'; args: TaskCreateArgs };
export type AnyPlan = CreatePlan | DemoPlan;
export type AnyTurn = Omit<AgentTurn, 'plan'> & { plan?: AnyPlan };
type TurnInput = Omit<AnyTurn, 'mode'>;

export interface MockWorld {
  tasks: () => TaskConfig[];
  accounts: () => Account[];
  logs: () => RunRecord[];
  createTask: (args: TaskCreateArgs) => Promise<unknown>;
  runTask: (taskId: string) => Promise<RunRecord | null>;
  updateTask: (taskId: string, patch: TaskPatch) => Promise<unknown>;
}

export interface MockRuntime {
  send(input: { sessionId: string; text: string; page: AgentPage }): Promise<AnyTurn>;
  preview(planId: string, args: TaskCreateArgs | TaskUpdateArgs): Promise<AnyPlan>;
  /** `onProgress` 在每一步状态变化时收到当前的步骤，用来画进度 */
  confirm(planId: string, onProgress?: (steps: AgentStep[]) => void): Promise<AnyTurn>;
  cancel(planId: string): Promise<void>;
}

const wait = (ms: number) => new Promise(resolve => setTimeout(resolve, ms));
const clock = () => new Date().toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit' });
const WEEKDAYS = [0, 1, 2, 3, 4, 5, 6];
const DIGITS = '一二三四五六七八九';
const digit = (char: string | undefined) => (char ? DIGITS.indexOf(char) + 1 : 0);
const weekdayLabel = (days: number[]) => days.length === 7 ? '每天' : days.length === 5 && days.every((day, index) => day === index + 1) ? '工作日' : days.length === 2 && days.includes(0) && days.includes(6) ? '周末' : days.length ? '每周 ' + [...days].sort((a, b) => a - b).map(day => '周' + '日一二三四五六'[day]).join('、') : '未选择';
const kindLabel = (task: TaskConfig) => task.kind === 'zepp-step' ? '刷步' : task.kind === 'daily-checkin' ? '签到' : task.kind === 'site-checkin' ? '站点签到' : '手动核验';
const place = (task: { cloud: boolean }) => task.cloud ? '云端' : '本机';
const timesText = (times: string[]) => times.join(' / ');
const validTime = (value: string) => /^([01]\d|2[0-3]):[0-5]\d$/.test(value);

/** 一个时间点：数字或中文字，可带冒号分钟，或「点半 / 一刻 / 三刻 / 十五 / 二十五」 */
const TIME = /(\d{1,2}|二十|十一|十二|十|[一二三四五六七八九])\s*(?:[:：]\s*(\d{1,2})|[点时]\s*(半|一刻|三刻|[一二三四五六七八九]?十[一二三四五六七八九]?分?|[一二三四五六七八九]分?)?)/;

/** 和桌面端一致：一刻 15 分、三刻 45 分，下午和晚上加 12，凌晨 12 点是 0 点 */
export function parseTime(text: string, context: string = text): string | null {
  const match = TIME.exec(text);
  if (!match) return null;
  const hour = /^\d/.test(match[1]) ? Number(match[1]) : /二十/.test(match[1]) ? 20 : /十/.test(match[1]) ? 10 + digit(match[1].slice(1)) : digit(match[1]);
  let minute = Number(match[2]) || 0;
  const unit = match[3] ?? '';
  const tens = /^([一二三四五六七八九])?十([一二三四五六七八九])?/.exec(unit);
  if (!match[2] && unit) minute = unit === '半' ? 30 : unit === '一刻' ? 15 : unit === '三刻' ? 45 : tens ? (tens[1] ? digit(tens[1]) : 1) * 10 + digit(tens[2]) : digit(unit[0]) * 10;
  // 「晚上」「凌晨」这些词看整句：一句话里有两个时间点时共用同一段
  const noon = /下午|晚上|傍晚/.test(context) && hour < 12 ? 12 : 0;
  const finalHour = /凌晨|早上|上午/.test(context) && hour === 12 ? 0 : hour + noon;
  if (finalHour > 23 || minute > 59) return null;
  return String(finalHour).padStart(2, '0') + ':' + String(minute).padStart(2, '0');
}

/** 这句话里的全部时间点，按出现顺序 */
const timesIn = (text: string) => [...text.matchAll(new RegExp(TIME.source, 'g'))].map(match => parseTime(match[0], text)).filter((time): time is string => !!time);

export function parseDays(text: string): number[] | 'unsupported' {
  if (/明天|一次|只跑一次|单次|节假日|法定工作日/.test(text)) return 'unsupported';
  if (/工作日|周一到周五|星期一到星期五/.test(text)) return [1, 2, 3, 4, 5];
  if (/周末|星期六日/.test(text)) return [0, 6];
  return WEEKDAYS;
}

/** 账号别名和桌面端一致：账号N 按配置顺序编号，「主账号」是第一个启用的，「备用」是第二个 */
function accountRef(text: string, accounts: Account[]): string | null {
  const enabled = accounts.filter(account => account.enabled);
  const numbered = text.match(/账号\s*(\d)|(\d)\s*号/);
  if (numbered) return accounts[Number(numbered[1] ?? numbered[2]) - 1] ? '账号' + (numbered[1] ?? numbered[2]) : null;
  if (/备用|第二个/.test(text)) return enabled[1] ? '账号' + (accounts.indexOf(enabled[1]) + 1) : null;
  if (/主账号|主号|第一个/.test(text)) return enabled[0] ? '账号' + (accounts.indexOf(enabled[0]) + 1) : null;
  return null;
}
const accountOf = (ref: string | null | undefined, accounts: Account[]) => (ref ? accounts[Number(ref.slice(2)) - 1] : undefined);

export function nextOccurrence(task: TaskConfig, now = new Date()) {
  if (!task.enabled) return { time: '—', day: '已暂停', at: Number.POSITIVE_INFINITY };
  for (let offset = 0; offset <= 7; offset++) {
    const date = new Date(now.getFullYear(), now.getMonth(), now.getDate() + offset);
    if (!task.schedule.weekdays.includes(date.getDay())) continue;
    for (const time of [...task.schedule.times].sort()) {
      const [hour, minute] = time.split(':').map(Number);
      const slot = new Date(date); slot.setHours(hour, minute, 0, 0);
      if (slot.getTime() > now.getTime()) return { time, day: offset === 0 ? '今天' : offset === 1 ? '明天' : offset + ' 天后', at: slot.getTime() };
    }
  }
  return { time: '待定', day: '暂无时点', at: Number.POSITIVE_INFINITY };
}

type Intent = 'execute' | 'runs' | 'update' | 'create' | 'chat' | 'get' | 'schedule';
function route(text: string): Intent {
  // 「执行」后面必须紧跟对象：「创建一个每天 9 点执行的任务」里的「执行」不算
  if (/(?:立即|马上|帮我|现在|直接|先).{0,5}(?:执行|运行|跑)|(?:执行|运行)(?:一下)?\s*(?:全部|所有)?\s*(?:任务|主号|主账号|备用|刷步)/.test(text)) return 'execute';
  if (/失败|错误|日志|异常|授权|记录/.test(text)) return 'runs';
  if (/改成|改为|换到|切到|切回|切换|改到|改回|调到|移到|撤销/.test(text)) return 'update';
  if (/创建|新建|新增|建一个|做个/.test(text) || (/刷步|步数/.test(text) && !/查|看看|记录|日志/.test(text))) return 'create';
  if (/你能做什么|你是谁|会什么|帮助/.test(text)) return 'chat';
  if (/它|这个|这项|那项|怎么样|什么时候|下次|呢/.test(text)) return 'get';
  return 'schedule';
}

/** 一个会话记得的东西：刚聊到的任务、还开着的那张创建计划卡、上一次改过的任务 */
interface Memory { lastTaskId?: string; draft?: string; applied?: { taskId: string; undo: TaskPatch } | null }
interface Stored { plan: AnyPlan; status: 'open' | 'running' | 'done' | 'cancelled'; memory: Memory }

/** 创建刷步任务的计划。字段来源分用户说明、默认值、待确认；缺的字段按 执行时间、账号 的顺序补 */
function createPlan(text: string, accounts: Account[]): { plan: AgentPlan; reply: string } {
  const times = timesIn(text);
  const days = parseDays(text);
  const ref = accountRef(text, accounts);
  const account = accountOf(ref, accounts);
  const base = {
    id: '', risk: 'write', tool: 'task.create', goal: '', target: '', location: '本机', missing: [], issues: [],
    impact: '新增 1 项本机定时任务，不影响现有计划',
    args: { name: '定时刷步', accountRefs: ref ? [ref] : [], times, weekdays: days === 'unsupported' ? [] : days },
    changes: [
      { field: 'name', label: '任务名称', after: '', source: 'default' },
      { field: 'account_refs', label: 'Zepp Life 账号', after: '', source: 'pending' },
      { field: 'times', label: '执行时间', after: '', source: 'pending' },
      { field: 'weekdays', label: '重复', after: '', source: 'default' },
      { field: 'jitter_mins', label: '随机延迟', after: '0–10 分钟', source: 'default' },
      { field: 'location', label: '执行位置', after: '本机', source: 'default' },
    ],
  } as AgentPlan;
  const reply = days === 'unsupported'
    ? '当前任务计划只支持按星期重复的时间表，这个描述还不能创建。你可以改成每天、工作日或周末定时刷步。'
    : !times.length
      ? (account ? '账号我记下了。' : '') + '你希望几点执行？请给我一个时间，例如早上 8:30。'
      : !account
        ? '时间和执行频率我记下了。要绑定哪个 Zepp Life 账号？'
        : '我整理了一份刷步任务计划。请检查账号、执行时间和星期，确认后才会保存并启用。';
  return { plan: base, reply };
}

/** 找到这句话说的任务。`includeCloud` 用于修改和查看：云端任务也要能被改回本机 */
function pickTask(text: string, tasks: TaskConfig[], accounts: Account[], memory: Memory, includeCloud = false) {
  const pool = tasks.filter(task => includeCloud || !task.cloud);
  const account = accountOf(accountRef(text, accounts), accounts);
  return pool.find(task => text.includes(task.name))
    || (account ? pool.find(task => task.kind === 'zepp-step' && task.account_id === account.id) : undefined)
    || pool.find(task => task.id === memory.lastTaskId)
    || pool.find(task => task.enabled && task.kind === 'zepp-step')
    || pool[0];
}

/** 修改现有任务的计划：改时间、换执行位置，或撤销上一次修改 */
function updatePlan(text: string, tasks: TaskConfig[], accounts: Account[], memory: Memory): { plan: DemoPlan; reply: string } | null {
  const task = pickTask(text, tasks, accounts, memory, true);
  if (!task) return null;
  const patch: TaskPatch = {};
  const changes: AgentChange[] = [];
  if (/撤销/.test(text)) {
    const undo = memory.applied?.taskId === task.id ? memory.applied.undo : null;
    if (!undo) return null;
    Object.assign(patch, undo);
    if (undo.times) changes.push({ field: 'times', label: '执行时间', before: timesText(task.schedule.times), after: timesText(undo.times), source: 'user' });
    if (undo.cloud !== undefined) changes.push({ field: 'cloud', label: '执行位置', before: place(task), after: undo.cloud ? '云端' : '本机', source: 'user' });
  } else {
    const times = timesIn(text);
    const before = times.length > 1 ? times[0] : times.length ? task.schedule.times[0] : undefined;
    const after = times[times.length - 1];
    if (after && before && after !== before && task.schedule.times.includes(before)) {
      patch.times = task.schedule.times.map(time => time === before ? after : time);
      changes.push({ field: 'times', label: '执行时间', before: timesText(task.schedule.times), after: timesText(patch.times), source: 'user' });
    }
    if (/云端/.test(text) && !task.cloud) {
      patch.cloud = true;
      changes.push({ field: 'cloud', label: '执行位置', before: '本机', after: '云端', source: 'user' });
    } else if (/本机|本地/.test(text) && task.cloud) {
      patch.cloud = false;
      changes.push({ field: 'cloud', label: '执行位置', before: '云端', after: '本机', source: 'user' });
    }
  }
  if (!changes.length) return null;
  memory.lastTaskId = task.id;
  const summary = changes.map(change => change.label + '：' + change.before + ' → ' + change.after).join('，');
  const accountIndex = accounts.findIndex(account => 'account_id' in task && account.id === task.account_id);
  const editable: TaskEditValues = {
    name: task.name,
    times: patch.times ?? task.schedule.times,
    weekdays: task.schedule.weekdays,
    jitterMins: task.schedule.jitter_mins,
    enabled: task.enabled,
    accountRefs: accountIndex >= 0 ? ['账号' + (accountIndex + 1)] : [],
  };
  return {
    plan: {
      id: '', risk: 'reversible', tool: 'task.update', goal: '修改「' + task.name + '」', target: task.name, location: patch.cloud === undefined ? place(task) : patch.cloud ? '云端' : '本机',
      changes, missing: [], issues: [], editable, args: { taskId: task.id, taskRef: task.id, patch },
      impact: '只改这项任务，下一次按新设置执行；账号和其他任务不变' + (task.enabled ? '' : '（任务现在是暂停状态，改完仍然暂停）'),
    },
    reply: '我理解你想把「' + task.name + '」的' + summary + '。确认后才会保存，保存完我会重新读一遍核对。',
  };
}

function scheduleCard(tasks: TaskConfig[]): AgentResultCard {
  const enabled = tasks.filter(task => task.enabled);
  const rows: AgentResultRow[] = [...enabled].sort((a, b) => nextOccurrence(a).at - nextOccurrence(b).at).map(task => {
    const next = nextOccurrence(task);
    return { id: task.id, title: task.name, subtitle: kindLabel(task) + ' · ' + place(task) + '执行', value: next.day + ' ' + next.time };
  });
  const paused = tasks.length - enabled.length;
  return { tool: 'task.list', title: '今天的执行安排', fetchedAt: clock(), rows, note: enabled.length + ' 项启用任务' + (paused ? ' · ' + paused + ' 项已暂停' : '') + ' · 刚刚读取 · 本机时间' };
}

function runCard(tasks: TaskConfig[], logs: RunRecord[]): { card: AgentResultCard; failures: number; attention: boolean } {
  const failed = logs.filter(record => record.failed > 0);
  const checkin = tasks.find(task => task.kind === 'daily-checkin' && task.enabled);
  const rows: AgentResultRow[] = failed.slice(0, 4).map(record => ({ id: record.task_id, title: record.task_name, subtitle: record.time, value: record.failed + ' 项失败', tone: 'danger' }));
  // 演示用的临期授权：没跑过失败任务时也能看到「需要关注」的样子
  if (checkin) rows.push({ id: checkin.id, title: checkin.name, subtitle: '授权状态', value: '2 天后到期', tone: 'warn' });
  return {
    card: { tool: 'run.list', title: '最近的执行记录', fetchedAt: clock(), rows, note: failed.length ? '以下记录需要你决定是否处理，我不会自行重试' : '没有失败的执行记录' },
    failures: failed.length,
    attention: !!checkin,
  };
}

const STEPS: Record<string, () => AgentStep[]> = {
  create: () => [
    { key: 'read', title: '读取当前配置', detail: '任务与账号已读取', state: 'pending' },
    { key: 'validate', title: '通过业务校验', detail: '账号与时间表可用', state: 'pending' },
    { key: 'save', title: '保存任务', detail: '写入本机任务计划', state: 'pending' },
    { key: 'verify', title: '重新读取并核对', detail: '确认任务已出现在计划里', state: 'pending' },
  ],
  run: () => [
    { key: 'read', title: '读取任务配置与执行权限', detail: '已读取当前工作区', state: 'pending' },
    { key: 'validate', title: '通过字段和调度校验', detail: '账号与执行位置可用', state: 'pending' },
    { key: 'run', title: '本机执行一次', detail: '正在运行，请稍候', state: 'pending' },
    { key: 'verify', title: '重新读取并核对结果', detail: '等待执行返回', state: 'pending' },
  ],
  update: () => [
    { key: 'read', title: '读取任务当前设置', detail: '已读取', state: 'pending' },
    { key: 'validate', title: '通过业务校验', detail: '时间表与执行位置可用', state: 'pending' },
    { key: 'save', title: '保存修改', detail: '写入本机任务计划', state: 'pending' },
    { key: 'verify', title: '重新读取并核对', detail: '确认新设置已生效', state: 'pending' },
  ],
};

export function createMockRuntime(world: MockWorld): MockRuntime {
  const plans = new Map<string, Stored>();
  const sessions = new Map<string, Memory>();
  let nextId = 0;
  const answer = (turn: TurnInput): AnyTurn => ({ mode: 'local', ...turn });
  /** 落下一份计划。计划 id 同时是幂等键，只能执行一次 */
  const stage = (plan: AnyPlan, memory: Memory): AnyPlan => {
    plan.id = 'plan-' + ++nextId;
    plans.set(plan.id, { plan, status: 'open', memory });
    return plan;
  };
  /** 一步走完；`work` 是这一步真正做的事 */
  async function through<T>(step: AgentStep, work: () => T | Promise<T>): Promise<T> {
    step.state = 'active';
    report();
    const out = await work();
    step.state = 'done';
    report();
    return out;
  }
  const fail = (step: AgentStep, detail: string) => { step.state = 'failed'; step.detail = detail; report(); };
  // confirm 执行期间把它指到调用方的进度回调
  let report: () => void = () => {};

  /** 按新的字段重新校验创建计划，不产生副作用，返回一份新的计划。计划卡上改字段和对话里补字段都走这里 */
  function revalidate(plan: CreatePlan, args: TaskCreateArgs): CreatePlan {
    const issues: string[] = [];
    const times = [...new Set(args.times.map(time => time.trim()))].sort();
    const account = accountOf(args.accountRefs[0], world.accounts());
    if (!args.name.trim()) issues.push('任务名称不能为空');
    if (!times.length) issues.push('请选择执行时间');
    times.forEach(time => { if (!validTime(time)) issues.push(time + ' 不是有效时间'); });
    if (!args.weekdays.length) issues.push('请至少选择一天');
    if (args.accountRefs.length && !account) issues.push('选择的账号不存在');
    if (account && !account.enabled) issues.push('账号 ' + maskUser(account.user) + ' 已停用');
    const source = (ok: boolean): AgentChange['source'] => ok ? 'user' : 'pending';
    return {
      ...plan,
      args: { ...args, times },
      missing: [...(!times.length ? ['执行时间'] : []), ...(!account ? ['账号'] : [])],
      issues,
      changes: plan.changes.map(change => change.field === 'name' ? { ...change, after: args.name, source: args.name === '定时刷步' ? 'default' : 'user' }
        : change.field === 'account_refs' ? { ...change, after: account ? maskUser(account.user) : '', source: source(!!account) }
          : change.field === 'times' ? { ...change, after: timesText(times), source: source(times.length > 0) }
            : change.field === 'weekdays' ? { ...change, after: weekdayLabel(args.weekdays), source: args.weekdays.length === 7 ? 'default' : 'user' } : change),
      goal: '创建一项' + (account ? '给 ' + maskUser(account.user) + ' 的' : '') + (args.weekdays.length === 7 ? '' : weekdayLabel(args.weekdays) + ' ') + (times[0] ? times[0] + ' ' : '') + '刷步任务',
    };
  }

  async function send({ sessionId, text }: { sessionId: string; text: string; page: AgentPage }): Promise<AnyTurn> {
    await wait(520);
    const tasks = world.tasks();
    const accounts = world.accounts();
    const memory = sessions.get(sessionId) ?? {};
    sessions.set(sessionId, memory);
    // 还开着一张缺字段的创建计划卡：这句话里的时间、账号、星期补回同一张卡
    const draft = memory.draft ? plans.get(memory.draft) : undefined;
    if (draft?.status === 'open' && draft.plan.tool === 'task.create' && !/撤销|云端|本机|执行|查|记录|日志|失败/.test(text)) {
      const times = timesIn(text);
      const ref = accountRef(text, accounts);
      const days = parseDays(text);
      const stated = /每天|工作日|周末|周一|星期/.test(text);
      if (times.length || ref || (stated && days !== 'unsupported')) {
        await wait(140);
        const plan = revalidate(draft.plan, { ...draft.plan.args, ...(times.length ? { times } : {}), ...(ref ? { accountRefs: [ref] } : {}), ...(stated && days !== 'unsupported' ? { weekdays: days } : {}) });
        draft.plan = plan;
        memory.draft = plan.missing.length ? plan.id : undefined;
        return answer({ outcome: plan.missing.length ? 'need_input' : 'awaiting_confirm', reply: plan.missing.length ? '已更新计划，还缺' + plan.missing.join('、') + '。' : '已更新计划，我再校验了一遍，没有问题。请再检查一下任务卡。', plan });
      }
    }
    switch (route(text)) {
      case 'chat':
        return answer({ outcome: 'answered', reply: '我可以帮你查今天的安排、看执行记录、创建刷步任务，或者在你确认后执行和修改任务。涉及保存或执行的事，我都会先给你一份计划。' });
      case 'schedule': {
        const card = scheduleCard(tasks);
        memory.lastTaskId = card.rows[0]?.id;
        return answer({ outcome: 'answered', reply: '今天有 ' + card.rows.length + ' 项启用任务，我按下一次执行时间列出来了。想看哪一项可以继续问我。', results: [card] });
      }
      case 'get': {
        const task = pickTask(text, tasks, accounts, memory, true);
        if (!task) return answer({ outcome: 'answered', reply: '当前没有可查看的任务。' });
        memory.lastTaskId = task.id;
        const next = nextOccurrence(task);
        return answer({
          outcome: 'answered', reply: '「' + task.name + '」' + (task.enabled ? '下一次在 ' + next.day + ' ' + next.time + ' 执行。' : '现在是暂停状态。'),
          results: [{ tool: 'task.get', title: '任务详情', fetchedAt: clock(), rows: [
            { id: task.id, title: task.name, subtitle: kindLabel(task) + ' · ' + place(task) + '执行', value: task.enabled ? next.day + ' ' + next.time : '已暂停' },
            { title: '执行时间', value: timesText(task.schedule.times) + ' · 随机延后 0–' + task.schedule.jitter_mins + ' 分钟' },
            { title: '重复', value: weekdayLabel(task.schedule.weekdays) },
          ] }],
        });
      }
      case 'runs': {
        const { card, failures, attention } = runCard(tasks, world.logs());
        return answer({
          outcome: failures ? 'failed' : 'answered', notice: failures ? '有 ' + failures + ' 条执行记录需要处理' : undefined,
          reply: failures ? '有执行记录没有成功。我没有重试，先把原因列给你，由你决定怎么处理。' : attention ? '现在没有失败的执行记录，不过有一项授权快到期了，可以先看一眼。' : '我看了当前可见的执行记录，没有失败。',
          results: [card],
        });
      }
      case 'create':
      case 'update': {
        const change = route(text) === 'update' ? updatePlan(text, tasks, accounts, memory) : null;
        if (change) return answer({ outcome: 'awaiting_confirm', reply: change.reply, plan: stage(change.plan, memory) });
        const made = createPlan(text, accounts);
        const checked = revalidate(made.plan as CreatePlan, made.plan.args as TaskCreateArgs);
        if (!checked.args.weekdays.length) checked.issues = ['当前任务计划只支持按星期重复的时间表，这个描述还不能创建'];
        const open = checked.missing.length > 0;
        const staged = stage(checked, memory);
        memory.draft = open ? staged.id : undefined;
        return answer({ outcome: open || checked.issues.length ? 'need_input' : 'awaiting_confirm', reply: made.reply, plan: staged });
      }
      case 'execute': {
        const task = pickTask(text, tasks, accounts, memory);
        if (!task) return answer({ outcome: 'unavailable', reply: '现在没有可以从本机执行的任务。' });
        memory.lastTaskId = task.id;
        const account = 'account_id' in task ? accounts.find(item => item.id === task.account_id) : undefined;
        const forcedFail = /演示失败|模拟失败/.test(text);
        return answer({
          outcome: 'awaiting_confirm',
          reply: task.enabled ? '我把这次执行整理成了计划。确认前不会运行任务，你可以先检查目标和影响。' : '这项任务现在是暂停状态，不能直接执行。',
          plan: stage({
            id: '', risk: 'external', tool: 'task.run', goal: '立即执行一次「' + task.name + '」', target: task.name, location: place(task),
            changes: [{ field: 'run', label: '操作对象', after: task.name + (account ? ' · ' + maskUser(account.user) : ''), source: 'user' }], missing: [],
            issues: task.enabled ? [] : ['任务已暂停，需要先恢复才能执行'],
            impact: '在' + place(task) + '立即运行 1 次' + (forcedFail ? '（这次会演示失败）' : '') + '，新增一条执行记录；定时计划和账号配置不变',
            args: { taskId: task.id, taskRef: task.id, forcedFail },
          }, memory),
        });
      }
    }
  }

  /** 执行计划：一步步走，读到真实结果后才给成功 */
  async function confirm(planId: string, onProgress?: (steps: AgentStep[]) => void): Promise<AnyTurn> {
    report = () => onProgress?.([]);
    const stored = plans.get(planId);
    if (!stored || stored.status !== 'open') return answer({ outcome: 'uncertain', reply: '这份计划已经处理过或已失效，我没有重复执行。' });
    stored.status = 'running';
    const { plan, memory } = stored;
    memory.draft = undefined;
    const steps = STEPS[plan.tool.slice(5)]();
    report = () => onProgress?.(steps.map(step => ({ ...step })));
    report();
    const done = (turn: TurnInput) => { stored.status = 'done'; return answer({ ...turn, progress: steps }); };
    await through(steps[0], () => wait(240));
    await through(steps[1], () => wait(240));

    if (plan.tool === 'task.create') {
      await through(steps[2], () => world.createTask(plan.args));
      steps[3].state = 'active';
    report();
      report();
      const account = accountOf(plan.args.accountRefs[0], world.accounts());
      const created = world.tasks().find(task => task.name === plan.args.name && (!account || ('account_id' in task && task.account_id === account.id)) && task.enabled);
      await wait(180);
      if (!created) {
        fail(steps[3], '没有读到刚保存的任务');
        return done({ outcome: 'uncertain', reply: '保存结果还不确定：我没有在计划里读到刚保存的任务。为避免重复创建，我没有再试，请先刷新计划页看一眼。' });
      }
      steps[3].state = 'done'; steps[3].detail = '新增 1 项任务，已启用';
      report();
      const next = nextOccurrence(created);
      return done({
        outcome: 'success', reply: '任务「' + plan.args.name + '」已创建并启用，我重新读过计划，它已经在里面了。',
        results: [{ tool: 'task.create', title: '保存结果', fetchedAt: clock(), rows: [
          { title: '任务', value: created.name }, { title: '下一次计划', value: next.day + ' ' + next.time },
          { title: '重复', value: weekdayLabel(created.schedule.weekdays) }, { title: '执行位置', value: place(created) + ' · 随机延后 0–' + created.schedule.jitter_mins + ' 分钟' }, { title: '状态', value: '已启用' },
        ], note: '已重新读取：新任务出现在计划里，随机延后规则与现有任务一致。' }],
      });
    }

    if (plan.tool === 'task.update') {
      const updatePlan = plan as DemoUpdatePlan;
      const taskId = updatePlan.args.taskId;
      const before = taskId ? world.tasks().find(task => task.id === taskId) : undefined;
      if (!before) { fail(steps[2], '找不到要修改的任务'); return done({ outcome: 'failed', reply: '找不到要修改的任务，我没有保存任何改动。' }); }
      await through(steps[2], () => world.updateTask(taskId!, updatePlan.args.patch));
      steps[3].state = 'active';
      report();
      const after = world.tasks().find(task => task.id === taskId);
      const applied = !!after && (updatePlan.args.patch.times === undefined || after.schedule.times.join() === updatePlan.args.patch.times.join()) && (updatePlan.args.patch.cloud === undefined || after.cloud === updatePlan.args.patch.cloud);
      await wait(180);
      if (!applied || !after) {
        fail(steps[3], '没有读到新设置');
        return done({ outcome: 'uncertain', reply: '修改已提交，但重新读取时没有看到新设置。我没有重复保存，请先打开任务确认。' });
      }
      steps[3].state = 'done';
      report();
      memory.applied = { taskId: before.id, undo: { ...(updatePlan.args.patch.times ? { times: before.schedule.times } : {}), ...(updatePlan.args.patch.cloud !== undefined ? { cloud: before.cloud } : {}) } };
      return done({
        outcome: 'success', reply: '「' + after.name + '」已按计划改好，我重新读过，新设置已生效。',
        results: [{ tool: 'task.update', title: '修改结果', fetchedAt: clock(), rows: plan.changes.map(change => ({ title: change.label, value: change.before + ' → ' + change.after })), note: '只改了这项任务，其他计划不变。不满意可以让我撤销。' }],
      });
    }

    const task = world.tasks().find(item => item.id === plan.args.taskId);
    if (!task || !task.enabled) {
      fail(steps[1], task ? '任务已暂停' : '找不到任务');
      return done({ outcome: 'failed', reply: '这次没有执行：' + (task ? '任务处于暂停状态，需要先恢复。' : '找不到对应的任务。') + '定时计划和其他任务都没有变化。' });
    }
    // 失败原因由执行方给出；演示失败只是其中一种
    let reason = '任务没有返回可用结果';
    let record: RunRecord | null = null;
    try { record = await through(steps[2], () => plan.args.forcedFail ? wait(700).then(() => null) : world.runTask(task.id)); }
    catch (error) { record = null; reason = error instanceof Error ? error.message : String(error); }
    if (!record) {
      if (plan.args.forcedFail) reason = '账号登录状态已失效（演示）';
      fail(steps[2], reason);
      return done({
        outcome: 'failed', reply: '执行没有完成：' + reason + '。我停在这里，没有自动重试，避免重复产生记录。可以先看任务详情，再决定怎么处理。',
        results: [{ tool: 'run.list', title: '错误摘要', fetchedAt: clock(), rows: [{ id: task.id, title: task.name, subtitle: place(task) + '执行', value: reason, tone: 'danger' }], note: '为避免重复产生副作用，这次没有自动重试。先核对任务状态，再决定是否重试。' }],
      });
    }
    steps[3].state = 'active';
    report();
    const verified = world.logs().some(item => item.id === record.id && item.success > 0);
    await wait(200);
    if (!verified) {
      fail(steps[3], '日志里没有读到这次结果');
      return done({ outcome: 'uncertain', reply: '任务返回了，但我在执行记录里没有读到这次结果。为避免重复执行，我没有再跑一次，请先看一眼执行日志。' });
    }
    steps[3].state = 'done'; steps[3].detail = '已新增 1 条成功记录';
    report();
    const first = record.results[0];
    return done({
      outcome: 'success', reply: '执行完成，我重新读了执行记录并核对：「' + task.name + '」演示执行成功，结果已写入日志。',
      results: [{ tool: 'task.run', title: '执行结果', fetchedAt: clock(), rows: [
        { title: '执行位置', value: place(task) + ' · 演示环境' },
        { title: '成功对象', value: record.results.filter(result => result.success).length + ' / ' + (record.results.length || 1) + (first?.step ? ' · ' + first.step.toLocaleString('en-US') + ' 步' : ' 个成功') },
        { title: '记录时间', value: record.time.split(' ')[1] || clock() }, { title: '原始计划', value: '保持不变' },
      ], note: '已重新读取：新增 1 条成功记录，没有重复执行或改动定时设置。' }],
    });
  }

  return {
    send,
    /** 用户在计划卡上改了字段：重新校验并更新计划，不产生副作用 */
    async preview(planId, args) {
      await wait(140);
      const stored = plans.get(planId);
      if (!stored || stored.status !== 'open') throw new Error('这份计划已经处理过或已失效');
      if (stored.plan.tool === 'task.create') {
        stored.plan = revalidate(stored.plan as CreatePlan, args as TaskCreateArgs);
      } else if (stored.plan.tool === 'task.update') {
        const storedUpdate = stored.plan as DemoUpdatePlan;
        const update = args as TaskUpdateArgs;
        const task = world.tasks().find(item => item.id === storedUpdate.args.taskId);
        if (!task) throw new Error('找不到要修改的任务');
        const previous = storedUpdate.args.patch;
        const patch: TaskPatch = {
          ...(update.name !== undefined && update.name !== task.name ? { name: update.name } : {}),
          ...(update.times && update.times.join() !== task.schedule.times.join() ? { times: update.times } : {}),
          ...(update.weekdays && update.weekdays.join() !== task.schedule.weekdays.join() ? { weekdays: update.weekdays } : {}),
          ...(update.jitterMins !== undefined && update.jitterMins !== task.schedule.jitter_mins ? { jitterMins: update.jitterMins } : {}),
          ...(update.accountRefs ? { accountRefs: update.accountRefs } : {}),
          ...(previous.cloud !== undefined ? { cloud: previous.cloud } : {}),
        };
        const accountIndex = 'account_id' in task ? world.accounts().findIndex(account => account.id === task.account_id) : -1;
        const editable: TaskEditValues = {
          name: update.name ?? task.name,
          times: update.times ?? task.schedule.times,
          weekdays: update.weekdays ?? task.schedule.weekdays,
          jitterMins: update.jitterMins ?? task.schedule.jitter_mins,
          enabled: update.enabled ?? task.enabled,
          accountRefs: update.accountRefs ?? (accountIndex >= 0 ? ['账号' + (accountIndex + 1)] : []),
        };
        const changes: AgentChange[] = [];
        if (patch.name !== undefined && patch.name !== task.name) changes.push({ field: 'name', label: '任务名称', before: task.name, after: patch.name, source: 'user' });
        if (patch.times) changes.push({ field: 'times', label: '执行时间', before: timesText(task.schedule.times), after: timesText(patch.times), source: 'user' });
        if (patch.weekdays) changes.push({ field: 'weekdays', label: '重复', before: weekdayLabel(task.schedule.weekdays), after: weekdayLabel(patch.weekdays), source: 'user' });
        if (patch.cloud !== undefined) changes.push({ field: 'cloud', label: '执行位置', before: place(task), after: patch.cloud ? '云端' : '本机', source: 'user' });
        stored.plan = { ...storedUpdate, editable, changes, args: { ...storedUpdate.args, patch }, location: patch.cloud === undefined ? place(task) : patch.cloud ? '云端' : '本机' };
      } else throw new Error('这份计划不支持编辑');
      return stored.plan;
    },
    confirm,
    async cancel(planId) {
      const stored = plans.get(planId);
      if (stored && stored.status === 'open') stored.status = 'cancelled';
    },
  };
}
