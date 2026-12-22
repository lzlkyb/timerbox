import { createRoot } from 'react-dom/client';
import { useEffect, useMemo, useRef, useState } from 'react';
import { Check, Clock3, Cloud, FileText, Play, Plus, RotateCcw, Search, Settings2, ShieldCheck, UsersRound, X } from 'lucide-react';
import '../../src/tokens.css';
import '../../src/App.css';
import './preview.css';
import './plan-preview.css';
import logo from '../../public/timerbox.svg?raw';
import TaskCard from '../../src/TaskCard';
import ScheduleOverview from '../../src/ScheduleOverview';
import TaskCreateModal, { type TaskCreatePlan } from '../../src/App/views/TaskCreateModal';
import AccountsView from '../../src/App/views/AccountsView';
import LogsView from '../../src/App/views/LogsView';
import BaseDialog from '../../src/BaseDialog';
import { VIEWS, THEME_ICONS, type NewCheckin } from '../../src/App/meta';
import { MODE_LABEL, MODE_HINT, THEME_MODES, applyTheme, type ThemeMode } from '../../src/theme';
import { api, KIND_LABEL, type Account, type CheckinResult, type DailyBinding, type RunRecord, type Schedule, type SiteConnection, type SiteTemplate, type Status, type TaskConfig, type TaskKind } from '../../src/api';
import { taskKey, type CloudSnapshot } from '../../src/planState';
import type { AgentResultAction } from '../../src/api/agent';
import { previewSchedule } from '../../src/timeEditor';
import { defaultStepSettings } from '../../src/zeppPlan';
import Editor from './Editor';
import AgentPanel from './AgentPanel';
import PetStageLive from './PetStageLive';
import { approachPet, dispatch as petEvent } from './petStore';
import type { PetState } from '../../src/api/agent';
import { createMockRuntime, type MockWorld } from './mockRuntime';
import UpgradePages from './UpgradePages';

const KEY = 'timerbox.design.current-ui.v1';
const PLAN_KEY = 'timerbox.design.plan-ui.v1';
const planOnly = new URLSearchParams(window.location.search).get('plan') === '1';
const days = [0,1,2,3,4,5,6];
const schedule = (times: string[]): Schedule => ({ times, weekdays: days, jitter_mins: 10 });
const stepTask = (id: string, account_id: string, times: string[], min_step: number, max_step: number): TaskConfig => ({
  ...defaultStepSettings(), id, name: '刷步', enabled: true, cloud: true, schedule: schedule(times),
  kind: 'zepp-step', account_id, min_step, max_step, verify: true,
});
const dailyTask = (id: string, name: string, site: 'workbuddy' | 'workbuddy-ai' | 'modelscope', time: string, cloud: boolean): TaskConfig => ({
  id, name, enabled: true, cloud, schedule: { ...schedule([time]), jitter_mins: 0 }, kind: 'daily-checkin', site, binding_id: 'binding-' + id,
});
const planInitial: TaskConfig[] = [
  stepTask('step-191', 'acc-191', ['06:30','12:39','22:49'], 24000, 36000),
  stepTask('step-li6', 'acc-li6', ['08:30','12:39','22:49'], 10800, 15000),
  dailyTask('wb-liang', 'WorkBuddy · 亮', 'workbuddy', '09:00', true),
  dailyTask('wb-l', 'WorkBuddy · L', 'workbuddy', '08:00', true),
  { id: 'router', name: 'AgentRouter 签到', enabled: true, cloud: false, schedule: schedule(['09:00']), kind: 'site-checkin', template: 'agentrouter.daily-login', connection: 'router-connection' },
  dailyTask('wb-senhe', 'WorkBuddy · 森禾🌳', 'workbuddy', '09:00', true),
  stepTask('step-784', 'acc-784', ['08:30','12:39','22:49'], 10800, 15000),
  dailyTask('wb-intl', 'WorkBuddy 国际版', 'workbuddy-ai', '08:00', false),
  dailyTask('modelscope', '魔搭 ModelScope', 'modelscope', '09:00', false),
];
const planAccounts: Account[] = [
  { id: 'acc-191', user: '1914520160lzl@gmail.com', password: '', enabled: true },
  { id: 'acc-li6', user: 'li6demo@gmail.com', password: '', enabled: true },
  { id: 'acc-784', user: '784demo@gmail.com', password: '', enabled: true },
];
const initial: TaskConfig[] = [
  { ...defaultStepSettings(), id: 'sample-1', name: '每日刷步 · 主号', enabled: true, cloud: false, schedule: schedule(['08:30','12:39','22:49']), kind: 'zepp-step', account_id: 'acc-1', min_step: 18000, max_step: 22000, verify: true },
  { ...defaultStepSettings(), id: 'sample-2', name: '每日刷步 · 备用号', enabled: true, cloud: false, schedule: schedule(['09:00','22:30']), kind: 'zepp-step', account_id: 'acc-2', min_step: 12000, max_step: 16000, verify: true },
  { id: 'sample-3', name: 'AgentRouter · 每日核验', enabled: true, cloud: false, schedule: { ...schedule(['09:10']), jitter_mins: 0 }, kind: 'daily-checkin', site: 'agentrouter' },
  { ...defaultStepSettings(), id: 'sample-4', name: '晚间刷步', enabled: false, cloud: false, schedule: schedule(['21:30']), kind: 'zepp-step', account_id: 'acc-1', min_step: 15000, max_step: 19000, verify: true },
];
const sampleAccounts: Account[] = [
  { id: 'acc-1', user: '13800001234', password: '', enabled: true },
  { id: 'acc-2', user: '13900005678', password: '', enabled: true },
];
const templates: SiteTemplate[] = [{ id: 'agentrouter.daily-login', label: 'AgentRouter', version: 1, origin: 'https://agentrouter.org', action: { Relogin: {} }, methods: [{ id: 'github', label: 'GitHub', verified: false }] }];
const connections: SiteConnection[] = [{ id: 'router-connection', template: 'agentrouter.daily-login', login_method: 'github', account_label: 'Gi***er', auth_state: 'ok', paused_tasks: [], verification: { first_day: '2026-12-12', verified_day: '2026-12-22' } }];
const wait = () => new Promise(resolve => setTimeout(resolve, 350));
function load(): TaskConfig[] { const defaults = planOnly ? planInitial : initial; const key = planOnly ? PLAN_KEY : KEY; try { const data = JSON.parse(localStorage.getItem(key) || 'null'); return Array.isArray(data) && data.every(t => t.id && t.schedule && t.kind) ? data : structuredClone(defaults); } catch { return structuredClone(defaults); } }
function timeStatus(t: TaskConfig) {
  const now = new Date();
  const next = previewSchedule(t.schedule, now);
  let next_run_at: number | null = null;
  if (t.enabled) for (let offset = 0; offset <= 7 && next_run_at === null; offset++) {
    const day = new Date(now.getFullYear(), now.getMonth(), now.getDate() + offset);
    if (!t.schedule.weekdays.includes(day.getDay())) continue;
    for (const time of [...t.schedule.times].sort()) {
      const [hour, minute] = time.split(':').map(Number);
      const slot = new Date(day); slot.setHours(hour, minute, 0, 0);
      if (slot > now) { next_run_at = slot.getTime() / 1000; break; }
    }
  }
  return { task_id: t.id, has_retry: t.id === 'router', next_run_at, next_run: t.enabled && next ? next.day + ' ' + next.time : '已暂停' };
}

function stepRun(id: string, account: string, time: string, before: number, after: number, target: number): RunRecord {
  const at = '2026-12-22 ' + time + ':00';
  return { id: 'run-' + id, task_id: id, task_name: '刷步', time: at, trigger: '定时', success: 1, failed: 0, results: [{
    user: account, success: true, step: target, cloud_step: after,
    reading: { business_day: '2026-12-22', before, before_at: at, after_at: at },
    device: 'Zepp Life', message: '已写入并回读确认', elapsed_ms: 820, from_cache: false,
  }] };
}
function checkinRun(id: string, name: string, site: string, template_id: string, time: string, reward: number, remaining: number): RunRecord {
  const at = '2026-12-22 ' + time + ':00';
  const checkin: CheckinResult = { site, template_id, template_version: 1, adapter_version: 'demo', login_method: 'token', account: name,
    business_day: '2026-12-22', outcome: { code: 'checked-in', receipt: 'checked_in=true' }, elapsed_ms: 640,
    balance: { reward: { amount: reward, unit: '积分' }, credits: { remaining, at } } };
  return { id: 'run-' + id, task_id: id, task_name: name, binding_id: 'binding-' + id, time: at, trigger: '定时', success: 1, failed: 0, results: [], checkin };
}
const sampleLogs: RunRecord[] = [
  stepRun('step-191', '191***.com', '10:58', 26744, 34130, 36000),
  checkinRun('wb-senhe', 'WorkBuddy · 森禾🌳', 'WorkBuddy', 'workbuddy.daily-login', '09:07', 100, 900.27),
  checkinRun('wb-liang', 'WorkBuddy · 亮', 'WorkBuddy', 'workbuddy.daily-login', '09:00', 100, 636.71),
  stepRun('step-784', '784***.com', '08:40', 11700, 11813, 15000),
  checkinRun('modelscope', '魔搭 ModelScope', '魔搭 ModelScope', 'modelscope.daily-login', '09:47', 200, 0),
  checkinRun('wb-intl', 'WorkBuddy 国际版', 'WorkBuddy 国际版', 'workbuddy-ai.daily-login', '09:47', 25, 274.81),
  { id: 'run-router', task_id: 'router', task_name: 'AgentRouter 签到', connection_id: 'router-connection', time: '2026-12-22 11:17:00', trigger: '定时', success: 0, failed: 1, results: [],
    checkin: { site: 'AgentRouter', template_id: 'agentrouter.daily-login', template_version: 1, adapter_version: 'demo', login_method: 'github', account: 'Gi***er', business_day: '2026-12-22', outcome: { code: 'retryable', detail: '上次执行失败，已进入重试队列' }, elapsed_ms: 700 } },
  stepRun('step-li6', 'li6***.com', '08:30', 11847, 12204, 15000),
  checkinRun('wb-l', 'WorkBuddy · L', 'WorkBuddy', 'workbuddy.daily-login', '08:00', 100, 1516.68),
];

// Every backend method is replaced before mounting. Form credentials stay out of preview storage.
Object.keys(api).forEach(key => { (api as unknown as Record<string, unknown>)[key] = async () => { throw new Error('此项需要正式软件服务，设计稿仅演示任务保存流程'); }; });

export function PreviewApp() {
  const [tasks, setTasks] = useState(load);
  const taskRef = useRef(tasks); taskRef.current = tasks;
  const [accounts, setAccounts] = useState(planOnly ? planAccounts : sampleAccounts);
  const [view, setView] = useState('plan');
  const [mode, setMode] = useState<ThemeMode>('light');
  const [reduceMotion, setReduceMotion] = useState(false);
  const [query, setQuery] = useState('');
  const [filter, setFilter] = useState('all');
  const [editing, setEditing] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [agentOpen, setAgentOpen] = useState(false);
  const [newCheckin, setNewCheckin] = useState<NewCheckin | null>(null);
  const [toast, setToast] = useState<{ text: string; tone?: string } | null>(null);
  const [note, setNote] = useState('');
  const [reset, setReset] = useState(false);
  const [running, setRunning] = useState<string | null>(null);
  const [logs, setLogs] = useState<RunRecord[]>(planOnly ? sampleLogs : []);
  const logRef = useRef(logs); logRef.current = logs;
  const accountsRef = useRef(accounts); accountsRef.current = accounts;
  const runningRef = useRef(running); runningRef.current = running;
  const [showAccount, setShowAccount] = useState(false);
  const [draftUser, setDraftUser] = useState('');
  const [draftPassword, setDraftPassword] = useState('');
  const checkinForm = useRef<HTMLFormElement>(null);
  const createDirtyRef = useRef(false);
  const toastTimer = useRef<number | undefined>(undefined);
  const runTimer = useRef<number | undefined>(undefined);
  function notify(text: string, tone?: 'info' | 'error') { setToast({ text, tone }); clearTimeout(toastTimer.current); toastTimer.current = window.setTimeout(() => setToast(null), 4500); if (tone === 'error') petEvent({ type: 'result', ok: false, now: Date.now() }); }
  useEffect(() => { applyTheme(mode); }, [mode]);
  useEffect(() => { document.documentElement.dataset.reduceMotion = String(reduceMotion); }, [reduceMotion]);
  // 首页只有一个定时器，在 petStore 里；这里只把用户活动告诉状态机
  useEffect(() => {
    const wake = () => petEvent({ type: 'activity', now: Date.now() });
    window.addEventListener('pointerdown', wake); window.addEventListener('keydown', wake);
    return () => { window.removeEventListener('pointerdown', wake); window.removeEventListener('keydown', wake); };
  }, [petEvent]);
  useEffect(() => { petEvent({ type: 'panel', open: agentOpen, now: Date.now() }); }, [agentOpen, petEvent]);
  useEffect(() => () => { clearTimeout(toastTimer.current); clearTimeout(runTimer.current); }, []);
  useEffect(() => {
    if (!creating) return;
    const mark = () => { createDirtyRef.current = true; };
    const form = checkinForm.current;
    form?.addEventListener('input', mark, true);
    form?.addEventListener('change', mark, true);
    return () => { form?.removeEventListener('input', mark, true); form?.removeEventListener('change', mark, true); };
  }, [creating]);
  async function persist(next: TaskConfig[]) {
    await wait();
    localStorage.setItem(planOnly ? PLAN_KEY : KEY, JSON.stringify(next));
    taskRef.current = next; setTasks(next);
  }
  function closeCreate() { setCreating(false); createDirtyRef.current = false; setNewCheckin(null); }
  async function addTask(kind: TaskKind, target?: string, binding?: DailyBinding, plan?: TaskCreatePlan) {
    const picked = kind === 'zepp-step' ? plan?.account_ids ?? [accountsRef.current[0]?.id ?? ''] : [''];
    const added = picked.map((account_id, index): TaskConfig => {
      const base = { id: 'demo-' + crypto.randomUUID(), name: (plan?.name || KIND_LABEL[kind]) + (picked.length > 1 ? ' · ' + (index + 1) : ''), enabled: true, cloud: false, schedule: plan?.schedule ?? schedule(['09:00']) };
      if (kind === 'zepp-step') return { ...defaultStepSettings(), ...base, kind, account_id, min_step: 18000, max_step: 22000, verify: true };
      if (kind === 'site-checkin') return { ...base, kind, template: newCheckin?.template || templates[0].id, connection: 'demo-connection' };
      if (kind === 'daily-checkin') return { ...base, name: plan?.name || binding?.alias || base.name, kind, site: binding?.site || 'workbuddy' };
      return { ...base, kind, site: target || 'workbuddy' };
    });
    await persist([...taskRef.current, ...added]);
    closeCreate(); setQuery(''); setFilter('all');
    notify('已创建 ' + added.length + ' 项任务，计划已保存');
    return added[0]?.id;
  }
  // These adapters only record the demo plan, never usernames, passwords or tokens.
  api.bindDailyLogin = async (auth, plan) => {
    await addTask('daily-checkin', undefined, { site: auth.site, alias: auth.alias, token: '' }, plan);
    return taskRef.current.at(-1)!.id;
  };
  api.startWorkbuddyLogin = async site => ({ site, state: 'demo', url: 'about:blank' });
  api.pollWorkbuddyLogin = async () => ({ status: 'ready', name: '演示账号', email: 'demo@example.com', account_type: 'demo', expires_at: 0 });
  api.commitWorkbuddyLogin = async auth => {
    const form = checkinForm.current;
    const text = form?.querySelector<HTMLTextAreaElement>('textarea')?.value || '09:00';
    const name = form?.querySelector<HTMLInputElement>('.create-name input')?.value;
    const timeValues = text.split(/[\s,，]+/).filter(Boolean);
    return (await addTask('daily-checkin', undefined, { site: auth.site === 'workbuddy-ai' ? 'workbuddy-ai' : 'workbuddy', alias: auth.alias, token: '' }, { name, schedule: schedule(timeValues) }))!;
  };
  function openTask(id: string) { setView('plan'); setEditing(id); }
  function executeOne(task: TaskConfig) {
    return new Promise<RunRecord>(resolve => {
      setRunning(task.id);
      runTimer.current = window.setTimeout(() => {
        const record: RunRecord = { id: crypto.randomUUID(), task_id: task.id, task_name: task.name, time: new Date().toLocaleString('sv-SE'), trigger: '手动', success: 1, failed: 0,
          results: [{ user: '演示账号', success: true, step: 18962, cloud_step: 18962, device: '本机', message: '原型模拟执行完成', elapsed_ms: 800, from_cache: false }] };
        // 日志先同步交给运行时，再排进界面：确认后的「回读核对」在执行返回后立刻读日志
        logRef.current = [record, ...logRef.current]; setLogs(logRef.current);
        setRunning(null);
        resolve(record);
      }, 800);
    });
  }
  function run(input: TaskConfig | TaskConfig[]) {
    if (running) return;
    const queue = Array.isArray(input) ? input : [input];
    if (!queue.length) return;
    petEvent({ type: 'enter', state: 'executing', now: Date.now() });
    notify('正在演示执行 ' + queue.length + ' 项任务');
    async function execute(index: number) {
      await executeOne(queue[index]);
      if (index + 1 < queue.length) await execute(index + 1);
      else { petEvent({ type: 'leave', state: 'executing', now: Date.now() }); petEvent({ type: 'result', ok: true, now: Date.now() }); notify('演示执行完成，可在执行日志查看'); }
    }
    void execute(0);
  }
  function openAgent() {
    // 先让玥玥招一下手，抬手那一帧出现后再打开面板
    petEvent({ type: 'greet', greeting: 'greet', now: Date.now() });
    window.setTimeout(() => setAgentOpen(true), 420);
  }
  function closeAgent() {
    // 先告诉状态机面板关了、对话里的状态都结束了，告别动作才排得进来
    (['listening', 'thinking', 'speaking', 'executing'] as PetState[]).forEach(state => petEvent({ type: 'leave', state, now: Date.now() }));
    petEvent({ type: 'panel', open: false, now: Date.now() }); petEvent({ type: 'greet', greeting: 'bye', now: Date.now() });
    setAgentOpen(false);
  }
  // 玥玥运行时看到的世界：始终读最新的任务和日志，所以只需要建一次
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const world = useMemo<MockWorld>(() => ({
    tasks: () => taskRef.current,
    accounts: () => accountsRef.current,
    logs: () => logRef.current,
    createTask: async args => {
      const picked = args.accountRefs.map(ref => accountsRef.current[Number(ref.slice(2)) - 1]?.id).filter(Boolean);
      await addTask('zepp-step', undefined, undefined, { name: args.name, schedule: { times: args.times, weekdays: args.weekdays, jitter_mins: 10 }, account_ids: picked });
    },
    runTask: async taskId => {
      const task = taskRef.current.find(item => item.id === taskId && item.enabled && !item.cloud);
      if (!task) throw new Error('这项任务现在不能从本机执行');
      if (runningRef.current) throw new Error('本机正在执行别的任务，等它结束再试');
      return executeOne(task);
    },
    updateTask: async (taskId, patch) => {
      await persist(taskRef.current.map(task => task.id !== taskId ? task
        : {
          ...task,
          ...(patch.name !== undefined ? { name: patch.name } : {}),
          ...(patch.times || patch.weekdays || patch.jitterMins !== undefined ? { schedule: {
            ...task.schedule,
            ...(patch.times ? { times: patch.times } : {}),
            ...(patch.weekdays ? { weekdays: patch.weekdays } : {}),
            ...(patch.jitterMins !== undefined ? { jitter_mins: patch.jitterMins } : {}),
          } } : {}),
          ...('account_id' in task && patch.accountRefs?.length ? { account_id: accountsRef.current[Number(patch.accountRefs[0].slice(2)) - 1]?.id ?? task.account_id } : {}),
          ...(patch.cloud !== undefined ? { cloud: patch.cloud } : {}),
        }));
    },
  }), []);
  // 设计稿的运行时：内存实现，接口与正式应用的 Tauri 运行时一致
  const runtime = useMemo(() => createMockRuntime(world), [world]);
  const device = 1;
  const cloudData = useMemo(() => {
    const data = new Map<string, CloudSnapshot>();
    tasks.filter(task => task.cloud).forEach(task => {
      const next = timeStatus(task).next_run_at;
      data.set(taskKey(device, task.id), { task: { local_id: task.id, kind: task.kind, name: task.name, executor: 'cloud', enabled: task.enabled,
        schedule: task.schedule, next_run_at: next, timezone: 'Asia/Shanghai', device_id: device, device_name: '这台设备', updated_at: Math.floor(Date.now() / 1000) } });
    });
    return data;
  }, [tasks]);
  const status: Status = { next_run: tasks.filter(t => t.enabled).map(timeStatus)[0]?.next_run || '', tasks: tasks.map(timeStatus), last: logs[0] || null, binding: null, running: null, unverified: [], config_notes: [], config_readonly: false };
  const filters = [['all','全部'],['local','本地'],['cloud','云端'],['attention','待处理'],['paused','已暂停']];
  function needsAttention(t: TaskConfig) { return timeStatus(t).has_retry || !t.schedule.times.length || !t.schedule.weekdays.length || (t.kind === 'zepp-step' && !accounts.some(a => a.id === t.account_id && a.enabled)); }
  function include(t: TaskConfig, f: string) { return f === 'all' || f === 'local' && !t.cloud || f === 'cloud' && t.cloud || f === 'paused' && !t.enabled || f === 'attention' && needsAttention(t); }
  const visible = tasks.filter(t => include(t, filter) && (t.name + (t.kind === 'zepp-step' ? accounts.find(a => a.id === t.account_id)?.user : t.kind)).toLowerCase().includes(query.trim().toLowerCase()));
  const selected = tasks.find(t => t.id === editing);
  return <div className={'app' + (planOnly ? ' plan-preview' : '')}>
    <header className="topbar"><div className="topbar-inner shell-width">
      <div className="brand"><img className="brand-mark" src={'data:image/svg+xml,' + encodeURIComponent(logo)} alt=""/><span>TimerBox</span></div>
      <nav className="workspace-nav" aria-label="主导航">{VIEWS.map(({ id, label, icon: Icon }) => <button key={id} aria-current={view === id ? 'page' : undefined} onClick={() => setView(id)}><Icon size={17}/>{label}</button>)}</nav>
      <div className="topbar-right"><button className="btn btn-ghost btn-sm cloud-entry" aria-current={view === 'cloud' ? 'page' : undefined} onClick={() => setView('cloud')}><Cloud size={15}/>云端</button>{!planOnly && <div className="upgrade-utilities" aria-label="设计稿补充页面"><button aria-current={view === 'membership' ? 'page' : undefined} onClick={() => setView('membership')}><ShieldCheck size={17}/>会员</button><button aria-current={view === 'admin' ? 'page' : undefined} onClick={() => setView('admin')}><UsersRound size={17}/>管理</button></div>}
        <div className="theme-switch" role="group" aria-label="界面主题">{THEME_MODES.map(m => { const Icon = THEME_ICONS[m]; return <button key={m} aria-pressed={mode === m} title={MODE_HINT[m]} onClick={() => setMode(m)}><Icon size={14}/><span>{MODE_LABEL[m]}</span></button>; })}</div>
      </div>
    </div></header>
    <main className="app-main"><div className="shell-width workspace">
      <section id="view-plan" hidden={view !== 'plan'} aria-label="任务计划">
        <div className="page-head"><div className="plan-title"><h1>任务计划</h1><time>{new Date().toLocaleDateString('zh-CN',{ month:'long', day:'numeric', weekday:'long' })}</time>{!planOnly && <p className="upgrade-page-description">安排自动执行，随时查看进度与结果。</p>}</div><div className="page-actions">
          <button className="btn btn-ghost" disabled={!!running || !tasks.some(t => t.enabled && !t.cloud)} onClick={() => run(tasks.filter(t => t.enabled && !t.cloud))}><Play size={15}/>执行本机任务</button>
          <button className="btn btn-primary" onClick={() => { createDirtyRef.current = false; setCreating(true); }}><Plus size={16}/>新建任务</button>
        </div></div>
        <div className="schedule-pet-anchor"><ScheduleOverview tasks={tasks} remote={[]} device={device} cloudData={cloudData} status={status} last={logs[0] || null} showBrandMarkers={planOnly} onLocate={key => { const match = tasks.find(t => key.endsWith(t.id)); if (match) openTask(match.id); }}/><PetStageLive view={view} pending={tasks.filter(needsAttention).map(t => '「' + t.name + '」待处理')} onGreet={approachPet} onOpen={openAgent}/></div>
        <div className="task-list-toolbar"><div className="task-filter" role="group" aria-label="筛选任务">{filters.map(([f,label]) => <button key={f} className={f === 'attention' && tasks.some(needsAttention) ? 'has-attention' : undefined} aria-pressed={filter === f} data-count={tasks.filter(t => include(t,f)).length} onClick={() => setFilter(f)}>{label}</button>)}</div>
          <label className="task-search"><Search size={15}/><input type="search" aria-label="搜索任务或账号" placeholder="搜索任务或账号" value={query} onChange={e => setQuery(e.target.value)}/></label></div>
        <div className="plan-workspace"><div className="panel task-list">
          {visible.length > 0 && <div className="task-column-head" aria-hidden="true"><span>任务 / 账号</span><span>下次执行 / 计划</span><span>状态 / 最近结果</span><span>操作</span></div>}
          {visible.map(task => <div key={task.id} onClickCapture={e => {
            // Keep the real TaskCard row; its editor entry opens the proposed save-based drawer.
            if ((e.target as HTMLElement).closest('.task-name,.task-meta,.expand-task,.task-result')) { e.stopPropagation(); openTask(task.id); }
            if ((e.target as HTMLElement).closest('.task-actions .btn') && task.kind !== 'zepp-step') { e.stopPropagation(); run(task); }
          }}><TaskCard task={task} snapshot={cloudData.get(taskKey(device, task.id))} tasks={tasks} accounts={accounts} connections={connections} templates={templates} status={timeStatus(task)} record={logs.find(l => l.task_id === task.id)} running={!!running} runningTaskId={running}
            onChange={patch => { void persist(taskRef.current.map(t => t.id === task.id ? { ...t, ...patch } : t)).then(() => notify('任务设置已保存')).catch(() => notify('保存失败，请重试', 'error')); }}
            onSetCloud={async (target, enabled) => { await persist(taskRef.current.map(t => t.id === target.id ? { ...t, cloud: enabled } : t)); notify('已切换为' + (enabled ? '云端' : '本地') + '执行'); }}
            onCommit={async () => true} onChangeSchedule={() => {}} onRun={() => run(task)} onRemove={() => {}} onNotify={notify}/></div>)}
          {!visible.length && <div className="empty"><Search size={24}/><strong>没有符合筛选条件的任务</strong><button className="btn btn-ghost btn-sm" onClick={() => { setQuery(''); setFilter('all'); }}>显示全部任务</button></div>}
        </div></div>
      </section>
      <AccountsView active={view === 'accounts'} accounts={accounts} tasks={tasks} onViewTask={openTask} showAdd={showAccount} onOpenAdd={() => setShowAccount(true)} onAddDaily={() => notify('请让盒仔玥玥帮你创建任务')} onAddWebsite={() => notify('本次设计稿暂不演示添加站点')} onCloseAdd={() => { setShowAccount(false); setDraftPassword(''); }} draftUser={draftUser} draftPassword={draftPassword} onDraftUser={setDraftUser} onDraftPassword={setDraftPassword}
        onAdd={() => { if (!draftUser.trim()) return; setAccounts(a => [...a, { id: crypto.randomUUID(), user: draftUser, password: '', enabled: true }]); setDraftUser(''); setDraftPassword(''); setShowAccount(false); notify('演示账号已添加'); }}
        onSavePassword={() => notify('设计稿不保存账号密码')} onToggle={(user, enabled) => { setAccounts(a => a.map(x => x.user === user ? { ...x, enabled } : x)); notify('账号状态已更新'); }} onRemove={() => notify('本次设计稿暂不演示移除账号')} confirmRemove={null}/>
      <LogsView active={view === 'logs'} logs={logs} last={logs[0] || null} tasks={tasks} onViewTask={openTask} onClear={() => { setLogs([]); notify('演示日志已清空'); }}/>
      {['cloud','membership','admin','settings'].includes(view) && <UpgradePages page={view} navigate={setView} notify={notify} reduce={reduceMotion} setReduce={setReduceMotion}/>}
    </div></main>
    <footer className="app-footer"><div className="footer-inner shell-width"><span className="footer-status"><Clock3 size={14}/>{tasks.filter(t => t.enabled).length} 项定时计划 · {accounts.filter(a => a.enabled).length} 个已启用账号{planOnly ? ' · ' + connections.length + ' 个站点账号' : ''}</span><div className="footer-actions">
      {!planOnly && <><span className="prototype-meta">全局升级设计稿 · 演示数据</span><button className="footer-button" onClick={() => setReset(true)}><RotateCcw size={14}/>重置演示</button></>}<button className="footer-button" onClick={() => setView('logs')}><FileText size={14}/>日志文件</button>{planOnly && <button className="footer-button" onClick={() => notify('请在客户端设置页检查更新') }><RotateCcw size={14}/>软件更新</button>}</div></div></footer>
    {creating && <TaskCreateModal accounts={accounts} tasks={tasks} templates={templates} onTemplates={() => {}} newCheckin={newCheckin} onNewCheckin={setNewCheckin} onAddTask={addTask} onReload={async () => {}} onCreateCheckin={async plan => { await addTask('site-checkin', undefined, undefined, plan); }} onClose={closeCreate} onNotify={notify} checkinForm={checkinForm}/>}
    {view !== 'plan' && <PetStageLive floating view={view} onGreet={approachPet} onOpen={openAgent}/>}
    <AgentPanel open={agentOpen} page={view === 'plan' || view === 'accounts' || view === 'logs' || view === 'settings' ? view : 'plan'} source="demo" runtime={runtime}
      accounts={accounts} taskCount={tasks.length} enabledTaskCount={tasks.filter(t => t.enabled).length} accountCount={accounts.filter(a => a.enabled).length}
      onClose={closeAgent} onOpenTask={id => { closeAgent(); if (id) openTask(id); }} onOpenResult={(action: AgentResultAction) => { closeAgent(); if (action.page === 'logs') setView('logs'); else if (action.id) openTask(action.id); }} onOpenLogs={() => { closeAgent(); setView('logs'); }} onNotify={notify}/>
    {selected && <Editor key={selected.id} task={selected} accounts={accounts} close={() => setEditing(null)} save={async value => { await persist(taskRef.current.map(t => t.id === value.id ? value : t)); notify('已保存，新的计划已生效'); }} remove={() => { void persist(taskRef.current.filter(t => t.id !== selected.id)).then(() => { setEditing(null); notify('任务已删除'); }).catch(() => notify('删除失败，请重试','error')); }}/ >}
    {note && <BaseDialog className="prototype-confirm" aria-label="设计稿范围" onDismiss={() => setNote('')}><h2>交互设计稿</h2><p>{note}</p><div className="modal-actions"><button className="btn btn-primary" onClick={() => setNote('')}>知道了</button></div></BaseDialog>}
    {reset && <BaseDialog className="prototype-confirm" aria-label="重置演示" onDismiss={() => setReset(false)}><h2>恢复初始演示数据？</h2><p>此设计稿中保存的任务修改会被清除。</p><div className="modal-actions"><button className="btn btn-ghost" onClick={() => setReset(false)}>取消</button><button className="btn btn-primary" onClick={() => { void persist(structuredClone(planOnly ? planInitial : initial)).then(() => { setReset(false); setAccounts(planOnly ? planAccounts : sampleAccounts); setLogs(planOnly ? sampleLogs : []); setFilter('all'); setQuery(''); notify('已恢复初始演示数据'); }).catch(() => notify('重置失败，请重试', 'error')); }}>恢复初始数据</button></div></BaseDialog>}
    {toast && !editing && <div className={'prototype-toast' + (agentOpen ? ' is-beside-agent' : '')} role={toast.tone === 'error' ? 'alert' : 'status'}><Check size={16}/>{toast.text}<button className="icon-btn" aria-label="关闭提示" onClick={() => setToast(null)}><X size={14}/></button></div>}
  </div>;
}
createRoot(document.getElementById('root')!).render(<PreviewApp/>);

