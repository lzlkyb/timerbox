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
export type AnyTurn = Omit<AgentTurn, 'plan'> & { plan?: AnyPlan; choices?: string[]; retryText?: string; selectedId?: string };
export type Question = { sessionId: string; text: string; page: AgentPage; selectedId?: string | null; slot?: string; signal?: AbortSignal };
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
  send(input: Question): Promise<AnyTurn>;
  preview(planId: string, args: TaskCreateArgs | TaskUpdateArgs): Promise<AnyPlan>;
  /** `onProgress` 在每一步状态变化时收到当前的步骤，用来画进度 */
  confirm(planId: string, onProgress?: (steps: AgentStep[]) => void): Promise<AnyTurn>;
  scenario: 'normal' | 'failure' | 'unknown';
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
  if (/周末不|周末别|周末停|跳过周末|除了?周末|工作日|周一到周五|星期一到星期五/.test(text)) return [1, 2, 3, 4, 5];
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
  if (/创建|新建|新增|建一个|做个/.test(text) || (/刷步|步数/.test(text) && !/查|看看|记录|日志|什么时候|下次|呢/.test(text))) return 'create';
  if (/你能做什么|你是谁|会什么|帮助/.test(text)) return 'chat';
  if (/它|这个|这项|那项|怎么样|什么时候|下次|呢/.test(text)) return 'get';
  return 'schedule';
}

/** 一个会话记得的东西：刚聊到的任务、还开着的那张创建计划卡、上一次改过的任务 */
interface Memory { lastTaskId?: string; draft?: string; applied?: { taskId: string; undo: TaskPatch; version: string } | null }
interface Stored { plan: AnyPlan; version?: string; slot?: string; status: 'open' | 'running' | 'done' | 'cancelled'; memory: Memory }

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
  const named = pool.filter(task => text.includes(task.name));
  if (named.length > 1) return named.find(task => task.id === memory.lastTaskId);
  const matches = named.length ? named : account ? pool.filter(task => task.kind === 'zepp-step' && task.account_id === account.id && task.enabled) : [];
  if (named.length || account) return matches.length === 1 ? matches[0] : undefined;
  return pool.find(task => task.id === memory.lastTaskId) ?? (pool.length === 1 ? pool[0] : undefined);
}

function updatePlan(task: TaskConfig, patch: TaskPatch, undo: boolean): DemoUpdatePlan {
  const changes: AgentChange[] = [];
  const unchanged = task.schedule.times.filter(time => patch.times?.includes(time));
  if (patch.times) changes.push({ field: 'times', label: '执行时间',
    before: timesText(task.schedule.times.filter(time => !unchanged.includes(time))),
    after: timesText(patch.times.filter(time => !unchanged.includes(time))), source: 'user' });
  if (patch.weekdays) changes.push({ field: 'weekdays', label: '重复', before: weekdayLabel(task.schedule.weekdays), after: weekdayLabel(patch.weekdays), source: 'user' });
  if (patch.cloud !== undefined) changes.push({ field: 'cloud', label: '执行位置', before: place(task), after: patch.cloud ? '云端' : '本机', source: 'user' });
  return {
    id: '', risk: 'reversible', tool: 'task.update', goal: (undo ? '撤销对' : '修改') + '「' + task.name + '」', target: task.name,
    location: (patch.cloud ?? task.cloud) ? '云端' : '本机', changes, missing: [], issues: [], args: { taskId: task.id, taskRef: task.id, patch },
    impact: (task.enabled ? '修改整条重复计划。' : '修改后仍为暂停状态。') + (unchanged.length ? timesText(unchanged) + ' 保持不变。' : ''),
  };
}

function scheduleCard(tasks: TaskConfig[]): AgentResultCard {
  const enabled = tasks.filter(task => task.enabled);
  const rows: AgentResultRow[] = [...enabled].sort((a, b) => nextOccurrence(a).at - nextOccurrence(b).at).map(task => {
    const next = nextOccurrence(task);
    return { id: task.id, title: task.name, subtitle: kindLabel(task) + ' · ' + place(task) + '执行', value: next.day + ' ' + next.time };
  });
  const paused = tasks.length - enabled.length;
  return { tool: 'task.list', title: '执行安排', fetchedAt: clock(), rows, note: enabled.length + ' 项启用任务' + (paused ? ' · ' + paused + ' 项已暂停' : '') + ' · 刚刚读取 · 本机时间' };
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
    const target = plan.tool !== 'task.create' ? world.tasks().find(t => t.id === plan.args.taskId) : undefined;
    plans.set(plan.id, { plan, version: JSON.stringify(target), status: 'open', memory });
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

  async function send({ sessionId, text, selectedId, slot, signal }: Question): Promise<AnyTurn> {
    // 停止后立即释放输入框，且不再更新本轮引用或草稿。
    await new Promise<void>((resolve, reject) => {
      const timer = window.setTimeout(resolve, 520);
      signal?.addEventListener('abort', () => { clearTimeout(timer); reject(signal.reason); }, { once: true });
    });
    signal?.throwIfAborted();
    const tasks = world.tasks();
    const accounts = world.accounts();
    const memory = sessions.get(sessionId) ?? {};
    sessions.set(sessionId, memory);
    if (selectedId !== undefined) memory.lastTaskId = selectedId ?? undefined;
    // 还开着一张创建计划卡：这句话里的时间、账号、星期补回同一张卡
    const draft = memory.draft ? plans.get(memory.draft) : undefined;
    if (draft?.status === 'open' && draft.plan.tool === 'task.create' && !/撤销|云端|本机|执行|查|记录|日志|失败/.test(text)) {
      const times = timesIn(text);
      const ref = accountRef(text, accounts);
      const days = parseDays(text);
      const stated = /每天|工作日|周末|周一|星期/.test(text);
      if (times.length || ref || (stated && days !== 'unsupported')) {
        signal?.throwIfAborted();
        const plan = revalidate(draft.plan, { ...draft.plan.args, ...(times.length ? { times } : {}), ...(ref ? { accountRefs: [ref] } : {}), ...(stated && days !== 'unsupported' ? { weekdays: days } : {}) });
        draft.plan = plan;
        memory.draft = plan.id;
        return answer({ outcome: plan.missing.length ? 'need_input' : 'awaiting_confirm', reply: plan.missing.length ? '已更新计划，还缺' + plan.missing.join('、') + '。' : '已更新计划，我再校验了一遍，没有问题。请再检查一下任务卡。', plan });
      }
    }
    const correction = draft?.status === 'open' && draft.plan.tool === 'task.update' && !draft.plan.goal.startsWith('撤销对')
      && !/查看|查询|记录|创建|新建|立即执行|什么时候/.test(text) && (TIME.test(text) || /每天|工作日|周末/.test(text));
    const choose = (items: TaskConfig[]) => answer({ outcome: 'need_input', reply: '你说的是哪一项？', retryText: text, results: [scheduleCard(items)] });
    switch (correction ? 'update' : route(text)) {
      case 'chat':
        return answer({ outcome: 'answered', reply: '我可以帮你查今天的安排、看执行记录、创建刷步任务，或者在你确认后执行和修改任务。涉及保存或执行的事，我都会先给你一份计划。' });
      case 'schedule': {
        const remaining = /还剩|还有|剩下/.test(text);
        const card = scheduleCard(remaining ? tasks.filter(t => nextOccurrence(t).day === '今天') : tasks);
        const count = card.rows.length;
        memory.lastTaskId = count === 1 ? card.rows[0].id : undefined;
        if (!count) return answer({ outcome: 'answered', reply: remaining ? '今天没有待执行的计划了。' : '当前没有启用的任务。' });
        return answer({ outcome: 'answered', selectedId: memory.lastTaskId, reply: remaining ? '今天还有 ' + count + ' 项待执行。' : '共 ' + count + ' 项启用任务，按下次执行时间排列。', results: [card] });
      }
      case 'get': {
        const task = pickTask(text, tasks, accounts, memory, true);
        if (!task) return tasks.some(t => t.enabled) ? choose(tasks) : answer({ outcome: 'answered', reply: '当前没有可查看的任务。' });
        memory.lastTaskId = task.id;
        const next = nextOccurrence(task);
        return answer({
          outcome: 'answered', selectedId: task.id, reply: '「' + task.name + '」' + (task.enabled ? '下一次在 ' + next.day + ' ' + next.time + ' 执行。' : '现在是暂停状态。'),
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
      case 'update': {
        const undo = /撤销/.test(text);
        const reference = correction && !selectedId && draft.plan.tool === 'task.update' ? { lastTaskId: draft.plan.args.taskId } : memory;
        const task = undo ? tasks.find(t => t.id === memory.applied?.taskId) : pickTask(text, tasks, accounts, reference, true);
        const explain = (reply: string) => answer({ outcome: 'answered', reply });
        if (!task) return undo ? explain('没有可撤销的修改。') : tasks.some(t => t.enabled) ? choose(tasks) : explain('没有匹配的任务。');
        const prior = draft?.status === 'open' && draft.plan.tool === 'task.update' && draft.plan.args.taskId === task.id && !undo ? draft : undefined;
        if (prior && prior.version !== JSON.stringify(task)) return explain('原计划已变化，请取消旧草稿后重新修改。');
        if (undo && memory.applied?.version !== JSON.stringify(task)) return explain('这项任务已经有其他修改，不能直接撤销。请先查看任务。');
        const patch: TaskPatch = undo ? { ...memory.applied!.undo } : prior?.plan.tool === 'task.update' ? { ...prior.plan.args.patch } : {};
        let target = slot ?? prior?.slot;
        if (!undo) {
          const times = timesIn(text);
          const days = parseDays(text);
          if (days === 'unsupported') return explain('这里只能修改重复计划，请指定每天、工作日或周末。');
          if (TIME.test(text) && !times.length) return explain('时间无效，请用 00:00 到 23:59 之间的时间。');
          if (times.length) {
            const original = task.schedule.times;
            target = slot ?? (times.length > 1 ? times[0] : target ?? (original.length === 1 ? original[0] : undefined));
            if (!target || !original.includes(target)) return answer({ outcome: 'need_input', selectedId: task.id, reply: task.name + ' 有这些执行时间，改哪一个？', choices: original, retryText: text });
            const index = original.indexOf(target);
            let after = times[times.length - 1];
            // 上句说过晚上，这句只补「八点半」时沿用时段；明确给出早上或 08:30 则以本句为准。
            if (Number(patch.times?.[index].slice(0, 2)) >= 12 && !/[:：]|上午|早|凌晨|下午|晚上|傍晚/.test(text) && Number(after.slice(0, 2)) < 12) after = String(Number(after.slice(0, 2)) + 12) + after.slice(2);
            if (original.some((time, i) => time === after && i !== index)) return explain('这个时间已经在计划里了，换一个时间吧。');
            if (target === after) delete patch.times;
            else patch.times = original.map(time => time === target ? after : time);
          }
          if (/每天|工作日|周末|周一|星期/.test(text)) {
            if (days.join() === task.schedule.weekdays.join()) delete patch.weekdays;
            else patch.weekdays = days;
          }
          if (/云端|本机|本地/.test(text)) {
            if (/云端/.test(text) === task.cloud) delete patch.cloud;
            else patch.cloud = !task.cloud;
          }
        }
        const plan = updatePlan(task, patch, undo);
        if (!plan.changes.length) {
          if (!prior) return explain('与当前设置相同，无需保存。');
          // 改回原值时连同旧版本一起作废，避免历史卡片仍可提交。
          prior.status = 'cancelled';
          memory.draft = undefined;
          return answer({ outcome: 'cancelled', reply: '已改回原设置，无需保存。' });
        }
        if (prior) { plan.id = prior.plan.id; prior.plan = plan; }
        else stage(plan, memory);
        plans.get(plan.id)!.slot = target;
        memory.draft = plan.id;
        memory.lastTaskId = task.id;
        return answer({ outcome: 'awaiting_confirm', selectedId: task.id, reply: prior ? '已更新草稿，保存后生效。' : undo ? '确认后会恢复原来的设置。' : '看看这样安排可以吗？', plan });
      }
      case 'create': {
        if (!/刷步|步数/.test(text)) return answer({ outcome: 'need_input', reply: '你想创建哪种任务？可以告诉我刷步时间和账号，其他类型请在计划页点「新建任务」。' });
        const made = createPlan(text, accounts);
        const checked = revalidate(made.plan as CreatePlan, made.plan.args as TaskCreateArgs);
        if (!checked.args.weekdays.length) checked.issues = ['当前任务计划只支持按星期重复的时间表，这个描述还不能创建'];
        const open = checked.missing.length > 0;
        const staged = stage(checked, memory);
        memory.draft = staged.id;
        return answer({ outcome: open || checked.issues.length ? 'need_input' : 'awaiting_confirm', reply: made.reply, plan: staged });
      }
      case 'execute': {
        const task = pickTask(text, tasks, accounts, memory);
        if (!task && tasks.some(t => t.enabled && !t.cloud)) return choose(tasks.filter(t => !t.cloud));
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
  async function confirm(this: MockRuntime, planId: string, onProgress?: (steps: AgentStep[]) => void): Promise<AnyTurn> {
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
      if (stored.version !== JSON.stringify(before) || this.scenario === 'failure') {
        fail(steps[2], '未提交修改');
        return done({ outcome: 'failed', reply: this.scenario === 'failure' ? '保存失败（演示），原计划没有改变。' : '原计划已经变化，没有覆盖新设置。请查看任务后重新修改。' });
      }
      const { patch } = updatePlan.args;
      try { await through(steps[2], () => world.updateTask(before.id, patch)); }
      catch { fail(steps[2], '保存失败'); return done({ outcome: 'failed', reply: '本地保存失败，原计划没有改变。' }); }
      steps[3].state = 'active';
      report();
      const after = world.tasks().find(task => task.id === taskId);
      const applied = this.scenario !== 'unknown' && !!after && (!patch.times || after.schedule.times.join() === patch.times.join())
        && (!patch.weekdays || after.schedule.weekdays.join() === patch.weekdays.join()) && (patch.cloud === undefined || after.cloud === patch.cloud);
      await wait(180);
      if (!applied || !after) {
        memory.applied = null;
        fail(steps[3], '没有读到新设置');
        return done({ outcome: 'uncertain', reply: '修改已提交，但重新读取时没有看到新设置。我没有重复保存，请先打开任务确认。' });
      }
      steps[3].state = 'done';
      report();
      memory.applied = plan.goal.startsWith('撤销对') ? null : { taskId: before.id, version: JSON.stringify(after), undo: {
        ...(patch.times && { times: before.schedule.times }), ...(patch.weekdays && { weekdays: before.schedule.weekdays }),
        ...(patch.cloud !== undefined && { cloud: before.cloud }),
      } };
      const next = nextOccurrence(after);
      return done({
        outcome: 'success', reply: (memory.applied ? '已改为' : '已恢复为') + weekdayLabel(after.schedule.weekdays) + ' ' + timesText(after.schedule.times),
        results: [{ tool: 'task.update', title: '修改结果', fetchedAt: clock(), rows: [
          { id: after.id, title: after.name, value: place(after) + ' · ' + (after.enabled ? '下次 ' + next.day + ' ' + next.time : '已暂停') },
        ] }],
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
    scenario: 'normal',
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
        const unchanged = task.schedule.times.filter(time => patch.times?.includes(time));
  if (patch.times) changes.push({ field: 'times', label: '执行时间',
    before: timesText(task.schedule.times.filter(time => !unchanged.includes(time))),
    after: timesText(patch.times.filter(time => !unchanged.includes(time))), source: 'user' });
        if (patch.weekdays) changes.push({ field: 'weekdays', label: '重复', before: weekdayLabel(task.schedule.weekdays), after: weekdayLabel(patch.weekdays), source: 'user' });
        if (patch.cloud !== undefined) changes.push({ field: 'cloud', label: '执行位置', before: place(task), after: patch.cloud ? '云端' : '本机', source: 'user' });
        stored.plan = { ...storedUpdate, editable, changes, args: { ...storedUpdate.args, patch }, location: patch.cloud === undefined ? place(task) : patch.cloud ? '云端' : '本机' };
      } else throw new Error('这份计划不支持编辑');
      return stored.plan;
    },
    confirm,
    async cancel(planId) {
      const stored = plans.get(planId);
      if (stored && stored.status === 'open') {
        stored.status = 'cancelled';
        if (stored.memory.draft === planId) stored.memory.draft = undefined;
      }
    },
  };
}
