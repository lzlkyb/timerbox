import { createRoot } from 'react-dom/client';
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { Check, Cloud, Play, Plus, RotateCcw, Search, Settings2, ShieldCheck, UsersRound, X, PanelLeftClose, PanelLeftOpen, Wifi, Minus, Square, Copy, Maximize2, ChevronDown, CircleHelp, Sun, Moon, Download, RefreshCw, CircleCheck, CircleAlert } from 'lucide-react';
import '../../src/tokens.css';
import '../../src/App.css';
import '../../src/styles/shell.css';
import './preview.css';
import { petAvatar } from '../../src/agent/petClips';
import './plan-preview.css';
import '../../src/styles/workspace.css';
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
import Yue from './Yue';
import { previewSchedule } from '../../src/timeEditor';
import { defaultStepSettings } from '../../src/zeppPlan';
import Editor from './Editor';
import AgentPanel from './AgentPanel';
import PetStageLive from './PetStageLive';
import { approachPet, dispatch as petEvent, trackPetActivity } from './petStore';
import { loadLocalPreferences, subscribeLocalAgentStorage } from '../../src/agent/localPreferences';
import type { PetState } from '../../src/api/agent';
import { createMockRuntime, type MockWorld } from './mockRuntime';
import UpgradePages, { SETTINGS_SECTIONS, type SettingsSectionId } from './UpgradePages';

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
  const [settingsSection, setSettingsSection] = useState<SettingsSectionId>('appearance');
  const [settingsSearch, setSettingsSearch] = useState('');
  const [settingsTarget, setSettingsTarget] = useState('');
  const previousView = useRef('plan');
  const [mode, setMode] = useState<ThemeMode>('light');
  const [reduceMotion, setReduceMotion] = useState(false);
  const [query, setQuery] = useState('');
  const [filter, setFilter] = useState('all');
  const [editing, setEditing] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [agentOpen, setAgentOpen] = useState(false);
  const agentOpener = useRef<HTMLElement | null>(null);
  useLayoutEffect(() => {
    // 显示面板会隐藏首页人物，必须在它重新可见后才能恢复键盘焦点。
    if (!agentOpen && document.activeElement === document.body && !document.querySelector('dialog[open]')) {
      agentOpener.current?.focus({ preventScroll: true });
    }
  }, [agentOpen]);
  const [sidebarCollapsed, setSidebarCollapsed] = useState(() => window.innerWidth <= 760);
  useEffect(() => {
    const narrow = window.matchMedia?.('(max-width: 760px)');
    const sync = () => setSidebarCollapsed(narrow.matches);
    narrow?.addEventListener?.('change', sync);
    return () => narrow?.removeEventListener?.('change', sync);
  }, []);
  const [windowPlatform, setWindowPlatform] = useState<'windows' | 'mac'>('windows');
  const [windowMaximized, setWindowMaximized] = useState(false);
  const [windowFullscreen, setWindowFullscreen] = useState(false);
  const [updateState, setUpdateState] = useState<'available' | 'downloading' | 'ready' | 'idle'>('available');
  const [newCheckin, setNewCheckin] = useState<NewCheckin | null>(null);
  const [toast, setToast] = useState<{ text: string; tone?: string } | null>(null);
  const [note, setNote] = useState('');
  const [reset, setReset] = useState(false);
  const [running, setRunning] = useState<string | null>(null);
  function enterSettings() { if (view !== 'settings') previousView.current = view; setSettingsSearch(''); setSettingsTarget(''); setView('settings'); }
  function returnFromSettings() { setSettingsSearch(''); setSettingsTarget(''); setView(previousView.current); }
  function openSetting(section: SettingsSectionId, target = '') { setSettingsSection(section); setSettingsTarget(target); setSettingsSearch(''); }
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
  useEffect(trackPetActivity, []);
  const [prefs, setPrefs] = useState(loadLocalPreferences);
  useEffect(() => subscribeLocalAgentStorage(() => setPrefs(loadLocalPreferences())), []);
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
    if (!agentOpen) agentOpener.current = document.activeElement as HTMLElement;
    // 初次挂载时不发送关闭事件，以免取消用户刚触发的招手。
    petEvent({ type: 'panel', open: true, now: Date.now() });
    setAgentOpen(true);
  }
  function closeAgent() {
    // 收起只结束对话表情，执行中的计划继续走完回读。
    (['listening', 'speaking'] as PetState[]).forEach(state => petEvent({ type: 'leave', state, now: Date.now() }));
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
  const notice = toast && !editing && <div className="prototype-toast" role={toast.tone === 'error' ? 'alert' : 'status'}><Check size={16}/>{toast.text}<button className="icon-btn" aria-label="关闭提示" onClick={() => setToast(null)}><X size={14}/></button></div>;
  return <div className={'app shell-redesign' + (agentOpen ? ' chatting' : '') + (planOnly ? ' plan-preview' : '') + (view === 'settings' ? ' settings-mode' : '') + (sidebarCollapsed ? ' sidebar-collapsed' : ' sidebar-expanded') + (windowMaximized ? ' window-maximized' : '') + (windowFullscreen ? ' window-fullscreen' : '')} data-platform={windowPlatform} data-window-mode={windowFullscreen ? 'fullscreen' : windowMaximized ? 'zoomed' : 'windowed'}>
    <aside className="app-sidebar" aria-label="应用侧边栏">
      <div className="sidebar-brand titlebar-drag-zone" data-tauri-drag-region="false" onDoubleClick={e => { if (!(e.target as HTMLElement).closest('button')) setWindowMaximized(v => !v); }}>
        <img className="brand-mark" src={'data:image/svg+xml,' + encodeURIComponent(logo)} alt=""/><span className="sidebar-brand-name">TimerBox</span>
      </div>
      {view === 'settings' ? <div className="settings-sidebar-mode">
        <button className="settings-back sidebar-nav-button" aria-label="返回工作区" title={sidebarCollapsed ? '返回工作区' : undefined} onClick={returnFromSettings}><PanelLeftOpen size={16}/><span>返回工作区</span></button>
        {sidebarCollapsed ? <button className="settings-search-collapsed" aria-label="搜索设置" title="搜索设置" onClick={() => setSidebarCollapsed(false)}><Search size={16}/></button> : <label className="settings-search"><Search size={14}/><input aria-label="搜索设置" type="search" placeholder="搜索设置…" value={settingsSearch} onChange={e => setSettingsSearch(e.target.value)} onKeyDown={event => {
          if (event.key !== 'Enter' || event.nativeEvent.isComposing) return;
          event.preventDefault();
          document.querySelector<HTMLButtonElement>('.settings-search-result')?.click();
        }}/>{settingsSearch && <button type="button" aria-label="清空设置搜索" onClick={() => setSettingsSearch('')}>×</button>}</label>}
        <nav className="settings-directory" aria-label="设置目录">
          {SETTINGS_SECTIONS.map(section => { const matches = section.items.filter(item => (section.label + ' ' + item[1] + ' ' + item[2]).toLowerCase().includes(settingsSearch.trim().toLowerCase())); if (settingsSearch && !matches.length) return null; return <div className="settings-directory-group" key={section.id}>
            {!sidebarCollapsed && <div className="settings-directory-label">{section.label}</div>}
            {settingsSearch ? matches.map(([target, label]) => <button key={target} className="settings-directory-item settings-search-result" aria-label={'搜索结果：' + label} title={sidebarCollapsed ? label : undefined} onClick={() => openSetting(section.id, target)}><Search size={15}/><span>{label}</span><small>{section.label}</small></button>) : <button className="settings-directory-item" aria-current={settingsSection === section.id ? 'page' : undefined} aria-label={section.label} title={sidebarCollapsed ? section.label + ' · ' + section.summary : undefined} onClick={() => openSetting(section.id)}><Settings2 size={16}/><span>{section.label}</span>{!sidebarCollapsed && <small>{section.summary}</small>}</button>}
          </div>; })}
          {settingsSearch && !SETTINGS_SECTIONS.some(section => section.items.some(item => (section.label + ' ' + item[1] + ' ' + item[2]).toLowerCase().includes(settingsSearch.trim().toLowerCase()))) && <p className="settings-search-empty">没有匹配项，试试“主题”或“免打扰”。</p>}
        </nav>
      </div> : <>
      <div className="sidebar-caption">工作区</div>
      <nav className="sidebar-nav" aria-label="主导航">
        {[...VIEWS.filter(item => item.id !== 'settings'), { id: 'cloud', label: '云端', icon: Cloud }].map(({ id, label, icon: Icon }) => <button key={id} aria-label={label} aria-current={view === id ? 'page' : undefined} title={sidebarCollapsed ? label : undefined} onClick={() => setView(id as string)}><Icon size={17}/><span>{label}</span>{id === 'plan' && tasks.some(needsAttention) && <i className="sidebar-alert" aria-label="有待处理事项"/>}{id === 'cloud' && <small className="sidebar-tier">PRO</small>}</button>)}
      </nav>
      {!planOnly && <nav className="sidebar-nav sidebar-extra" aria-label="设计稿补充页面"><button aria-label="会员" aria-current={view === 'membership' ? 'page' : undefined} onClick={() => setView('membership')}><ShieldCheck size={17}/><span>会员</span></button><button aria-label="管理" aria-current={view === 'admin' ? 'page' : undefined} onClick={() => setView('admin')}><UsersRound size={17}/><span>管理</span></button></nav>}
      <div className="sidebar-spacer"/>
      <div className="sidebar-ai-wrap"><button aria-label="与盒仔玥玥对话" className="sidebar-ai" title={sidebarCollapsed ? '和盒仔玥玥聊聊' : undefined} onClick={openAgent}><img className="sidebar-ai-avatar" src={petAvatar} alt=""/><span className="sidebar-ai-copy"><strong>盒仔玥玥</strong><small>点我聊聊 · AI 管家</small></span><span className="sidebar-ai-presence"/></button></div>
      <div className="sidebar-bottom">
        <div className="sidebar-settings-row">
        <button className="sidebar-settings-link" aria-label="设置" aria-current={view === 'settings' ? 'page' : undefined} title={sidebarCollapsed ? '设置' : undefined} onClick={enterSettings}><Settings2 size={17}/><span>设置</span></button>
        </div>
        <button className={'sidebar-update-badge update-slot update-slot-' + updateState} aria-label={updateState === 'available' ? '发现新版本，查看更新' : updateState === 'downloading' ? '更新下载中，查看进度' : updateState === 'ready' ? '更新已就绪，查看详情' : '检查软件更新'} title={updateState === 'available' ? '发现新版本 v0.7.0 · 点击查看更新' : updateState === 'downloading' ? '正在下载更新 · 68%' : updateState === 'ready' ? '更新已就绪 · 点击查看' : 'v0.6.0 · 点击检查更新'} onClick={() => { const next = updateState === 'available' ? 'downloading' : updateState === 'downloading' ? 'ready' : updateState === 'ready' ? 'idle' : 'available'; setUpdateState(next); notify(next === 'downloading' ? '正在下载 v0.7.0 · 68%' : next === 'ready' ? '更新已就绪，可重启安装' : next === 'idle' ? '当前已是最新版本 v0.7.0' : '发现新版本 v0.7.0'); }}>
          <span className="update-slot-icon">{updateState === 'downloading' ? <RefreshCw size={15}/> : updateState === 'ready' ? <CircleCheck size={15}/> : updateState === 'idle' ? <CircleAlert size={15}/> : <Download size={15}/>}</span>
          <span className="sidebar-update-copy"><strong>{updateState === 'available' ? '发现新版本' : updateState === 'downloading' ? '正在下载更新' : updateState === 'ready' ? '更新已就绪' : '当前已是最新'}</strong><small>{updateState === 'available' ? 'v0.7.0 · 点击查看' : updateState === 'downloading' ? '安装包下载中' : updateState === 'ready' ? '重启后完成更新' : 'TimerBox v0.6.0'}</small></span>
          <span className="sidebar-update-value">{updateState === 'available' ? '更新' : updateState === 'downloading' ? '68%' : updateState === 'ready' ? '重启' : '检查'}</span>
        </button>
        <button className="sidebar-settings-link" title={sidebarCollapsed ? '连接状态：运行正常' : undefined} onClick={() => { enterSettings(); openSetting('about','diagnostics'); notify('本地服务运行正常 · 点击设置查看详情'); }}><Wifi size={17}/><span className="sidebar-status-label"><i/>本地服务运行正常</span><ChevronDown className="sidebar-status-chevron" size={14}/></button>
        {!planOnly && <button className="sidebar-settings-link" title={sidebarCollapsed ? '重置演示' : undefined} onClick={() => setReset(true)}><RotateCcw size={17}/><span>重置演示</span></button>}
      </div>
      <div className="sidebar-version"><span className="sidebar-version-label">TimerBox 0.6.0</span><button className="sidebar-help icon-btn" aria-label="设计稿说明" title="使用演示数据，不连接服务端" onClick={() => setNote('这是基于当前真实页面组件制作的本地交互设计稿。任务、账号和窗口操作均为演示，不会写入正式应用。')}><CircleHelp size={15}/></button></div>
      </>}
    </aside>
    <div className="app-frame">
    <header className="topbar shell-topbar" data-tauri-drag-region="false">
      <div className="shell-topbar-left titlebar-drag-zone" data-tauri-drag-region="false" onDoubleClick={e => { if (!(e.target as HTMLElement).closest('button')) setWindowMaximized(v => !v); }}>
        <button className="sidebar-collapse icon-btn" aria-label={sidebarCollapsed ? '展开侧边栏' : '收起侧边栏'} aria-expanded={!sidebarCollapsed} title={sidebarCollapsed ? '展开侧边栏' : '收起侧边栏'} onClick={() => setSidebarCollapsed(v => !v)}>{sidebarCollapsed ? <PanelLeftOpen size={17}/> : <PanelLeftClose size={17}/>}</button>
        {view !== 'settings' && <><span className="topbar-kicker">TimerBox</span><span className="topbar-separator">/</span><strong>{view === 'plan' ? '工作台' : view === 'accounts' ? '账号' : view === 'logs' ? '执行日志' : view === 'cloud' ? '云端中心' : view === 'membership' ? '会员中心' : '管理'}</strong></>}
      </div>
      <div className="topbar-center-status"><span className="service-live-dot"/>本地任务服务正常</div>
      <button className="shell-theme-toggle" aria-label={mode === 'dark' ? '切换浅色' : '切换深色'} title={mode === 'dark' ? '切换浅色' : '切换深色'} onClick={() => setMode(mode === 'dark' ? 'light' : 'dark')}>{mode === 'dark' ? <Sun size={16}/> : <Moon size={16}/>}</button>
      <div className={'window-chrome window-chrome-' + windowPlatform} aria-label={windowPlatform === 'mac' ? 'macOS 窗口控件预览' : '窗口控件'}>
        {windowPlatform === 'mac' ? <><div className="mac-traffic"><button className="traffic-close" aria-label="关闭窗口" title="关闭窗口" onClick={() => notify('窗口将隐藏到托盘；本设计稿中保留当前页面')}/><button className="traffic-minimize" aria-label="最小化" title="最小化" onClick={() => notify('窗口已最小化到 Dock（交互预览）')}/><button className="traffic-zoom" aria-label={windowMaximized ? '还原窗口' : '缩放窗口'} title={windowMaximized ? '还原' : '缩放'} onClick={() => setWindowMaximized(v => !v)}/></div><button className="mac-fullscreen" title={windowFullscreen ? '退出全屏' : '进入全屏'} aria-label={windowFullscreen ? '退出全屏' : '进入全屏'} onClick={() => setWindowFullscreen(v => !v)}><Maximize2 size={15}/></button></> : <><button title="最小化" aria-label="最小化" onClick={() => notify('窗口已最小化（交互预览）')}><Minus size={15}/></button><button title={windowMaximized ? '还原' : '最大化'} aria-label={windowMaximized ? '还原窗口' : '最大化窗口'} onClick={() => setWindowMaximized(v => !v)}>{windowMaximized ? <Copy size={14}/> : <Square size={13}/>}</button><button className="window-close" title="关闭窗口" aria-label="关闭窗口" onClick={() => notify('窗口关闭遵循托盘和未保存内容规则（交互预览）')}><X size={16}/></button><button className="platform-switch" aria-label="切换 macOS 窗口预览" title="切换 macOS 窗口预览" onClick={() => { setWindowPlatform('mac'); setWindowFullscreen(false); }}><span>macOS</span></button></>}
        {windowPlatform === 'mac' && <button className="platform-switch mac-platform-switch" title="切换 Windows 窗口预览" onClick={() => setWindowPlatform('windows')}>Win</button>}
      </div>
    </header>
    <main className="app-main shell-main"><div className="shell-width workspace">
      <section id="view-plan" hidden={view !== 'plan'} aria-label="任务计划">
        <div className="page-head"><div className="plan-title"><h1 className="workspace-title">今日计划</h1><time>{new Date().toLocaleDateString('zh-CN',{ month:'long', day:'numeric', weekday:'long' })}</time></div><div className="page-actions">
          <button className="btn btn-ghost" disabled={!!running || !tasks.some(t => t.enabled && !t.cloud)} onClick={() => run(tasks.filter(t => t.enabled && !t.cloud))}><Play size={15}/>执行本机任务</button>
          <button className="btn btn-primary" onClick={() => { createDirtyRef.current = false; setCreating(true); }}><Plus size={16}/>新建任务</button>
        </div></div>
        <div className="schedule-pet-anchor"><ScheduleOverview tasks={tasks} remote={[]} device={device} cloudData={cloudData} status={status} last={logs[0] || null} showBrandMarkers onLocate={key => { const match = tasks.find(t => key.endsWith(t.id)); if (match) openTask(match.id); }}/>{view === 'plan' && <PetStageLive paused={agentOpen || reduceMotion || !!selected || creating} view={view} pending={tasks.filter(needsAttention).map(t => '「' + t.name + '」待处理')} onGreet={approachPet} onOpen={openAgent}><Yue paused={agentOpen || reduceMotion || !!selected || creating}/></PetStageLive>}</div>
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
      {['cloud','membership','admin','settings'].includes(view) && <UpgradePages page={view} navigate={setView} notify={notify} reduce={reduceMotion} setReduce={setReduceMotion} settingsSection={settingsSection} settingsTarget={settingsTarget} mode={mode} setMode={setMode}/>}
    </div>
      {prefs.floatingPet && view !== 'plan' && <div className="pet-dock"><PetStageLive floating paused={agentOpen || reduceMotion || !!selected || creating} view={view} onGreet={approachPet} onOpen={openAgent}><Yue paused={agentOpen || reduceMotion || !!selected || creating}/></PetStageLive></div>}
    </main>
    </div>
    {creating && <TaskCreateModal logs={logs} accounts={accounts} tasks={tasks} templates={templates} onTemplates={() => {}} newCheckin={newCheckin} onNewCheckin={setNewCheckin} onAddTask={addTask} onReload={async () => {}} onCreateCheckin={async plan => { await addTask('site-checkin', undefined, undefined, plan); }} onClose={closeCreate} onNotify={notify} checkinForm={checkinForm}/>}
    <AgentPanel open={agentOpen} notice={notice} page={view} runtime={runtime} accounts={accounts} tasks={tasks} collapsed={sidebarCollapsed} reduce={reduceMotion}
      onClose={closeAgent} onOpenSettings={() => { closeAgent(); enterSettings(); openSetting('pet', 'model'); }} onOpenTask={id => { closeAgent(); openTask(id); }} onOpenLogs={() => { closeAgent(); setView('logs'); }} onNotify={notify}/>
    {selected && <Editor key={selected.id} task={selected} accounts={accounts} close={() => setEditing(null)} save={async value => { await persist(taskRef.current.map(t => t.id === value.id ? value : t)); notify('已保存，新的计划已生效'); }} remove={() => { void persist(taskRef.current.filter(t => t.id !== selected.id)).then(() => { setEditing(null); notify('任务已删除'); }).catch(() => notify('删除失败，请重试','error')); }}/ >}
    {note && <BaseDialog className="prototype-confirm" aria-label="设计稿范围" onDismiss={() => setNote('')}><h2>交互设计稿</h2><p>{note}</p><div className="modal-actions"><button className="btn btn-primary" onClick={() => setNote('')}>知道了</button></div></BaseDialog>}
    {reset && <BaseDialog className="prototype-confirm" aria-label="重置演示" onDismiss={() => setReset(false)}><h2>恢复初始演示数据？</h2><p>此设计稿中保存的任务修改会被清除。</p><div className="modal-actions"><button className="btn btn-ghost" onClick={() => setReset(false)}>取消</button><button className="btn btn-primary" onClick={() => { void persist(structuredClone(planOnly ? planInitial : initial)).then(() => { setReset(false); setAccounts(planOnly ? planAccounts : sampleAccounts); setLogs(planOnly ? sampleLogs : []); setFilter('all'); setQuery(''); notify('已恢复初始演示数据'); }).catch(() => notify('重置失败，请重试', 'error')); }}>恢复初始数据</button></div></BaseDialog>}
    {!agentOpen && notice}
  </div>;
}
createRoot(document.getElementById('root')!).render(<PreviewApp/>);

