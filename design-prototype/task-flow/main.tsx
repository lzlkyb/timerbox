import { createRoot } from 'react-dom/client';
import { useEffect, useRef, useState } from 'react';
import { Check, Clock3, Cloud, FileText, Play, Plus, RotateCcw, Search, X } from 'lucide-react';
import '../../src/tokens.css';
import '../../src/App.css';
import './preview.css';
import logo from '../../public/timerbox.svg?raw';
import TaskCard from '../../src/TaskCard';
import ScheduleOverview from '../../src/ScheduleOverview';
import TaskCreateModal, { type TaskCreatePlan } from '../../src/App/views/TaskCreateModal';
import AccountsView from '../../src/App/views/AccountsView';
import LogsView from '../../src/App/views/LogsView';
import BaseDialog from '../../src/BaseDialog';
import { VIEWS, THEME_ICONS, type NewCheckin } from '../../src/App/meta';
import { MODE_LABEL, MODE_HINT, THEME_MODES, applyTheme, type ThemeMode } from '../../src/theme';
import { api, KIND_LABEL, type Account, type DailyBinding, type RunRecord, type Schedule, type SiteTemplate, type Status, type TaskConfig, type TaskKind } from '../../src/api';
import { previewSchedule } from '../../src/timeEditor';
import { defaultStepSettings } from '../../src/zeppPlan';
import Editor from './Editor';
import AgentPanel from './AgentPanel';
import './agent.css';
import petIdle from './pet-assets/idle.png?inline';
import petWalk from './pet-assets/walk.png?inline';
import petWave from './pet-assets/wave.png?inline';
import petClick from './pet-assets/click.png?inline';
import petSuccess from './pet-assets/success.png?inline';
import petError from './pet-assets/error.png?inline';
import petRest from './pet-assets/rest.png?inline';

const KEY = 'timerbox.design.current-ui.v1';
const days = [0,1,2,3,4,5,6];
const schedule = (times: string[]): Schedule => ({ times, weekdays: days, jitter_mins: 10 });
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
const wait = () => new Promise(resolve => setTimeout(resolve, 350));
type PetMood = 'idle' | 'walk' | 'click' | 'success' | 'error' | 'rest';
const petArt: Record<PetMood | 'wave', string> = { idle: petIdle, walk: petWalk, wave: petWave, click: petClick, success: petSuccess, error: petError, rest: petRest };
function FloatingPet({ mood, onOpen, onActivity, anchored = false }: { mood: PetMood; onOpen: () => void; onActivity: () => void; anchored?: boolean }) {
  const [hovered, setHovered] = useState(false);
  const shownMood = (mood === 'idle' || mood === 'walk') ? hovered ? 'wave' : 'idle' : mood;
  const message = mood === 'success' ? '耶，完成啦！' : mood === 'error' ? '我来帮你看看' : mood === 'rest' ? '呼……休息一下' : '盒仔玥玥 · 点我聊天';
  return <button type="button" className={'floating-pet' + (anchored ? ' is-anchored' : '') + (!['idle', 'walk'].includes(mood) ? ' is-reacting' : '')} aria-label="和盒仔玥玥聊天" title="和盒仔玥玥聊天" onClick={onOpen} onMouseEnter={() => { setHovered(true); onActivity(); }} onMouseLeave={() => setHovered(false)} onFocus={() => { setHovered(true); onActivity(); }} onBlur={() => setHovered(false)}>
    <span className="floating-pet-bubble">{message}</span>
    <span className={'floating-pet-art pet-art-' + shownMood} style={{ backgroundImage: `url("${petArt[shownMood]}")` }} aria-hidden="true"/>
    <span className="floating-pet-shadow" aria-hidden="true"/>
  </button>;
}
function load(): TaskConfig[] { try { const data = JSON.parse(localStorage.getItem(KEY) || 'null'); return Array.isArray(data) && data.every(t => t.id && t.schedule && t.kind) ? data : structuredClone(initial); } catch { return structuredClone(initial); } }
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
  return { task_id: t.id, has_retry: false, next_run_at, next_run: t.enabled && next ? next.day + ' ' + next.time : '已暂停' };
}

// Every backend method is replaced before mounting. Form credentials stay out of preview storage.
Object.keys(api).forEach(key => { (api as unknown as Record<string, unknown>)[key] = async () => { throw new Error('此项需要正式软件服务，设计稿仅演示任务保存流程'); }; });

export function PreviewApp() {
  const [tasks, setTasks] = useState(load);
  const taskRef = useRef(tasks); taskRef.current = tasks;
  const [accounts, setAccounts] = useState(sampleAccounts);
  const [view, setView] = useState('plan');
  const [mode, setMode] = useState<ThemeMode>('light');
  const [query, setQuery] = useState('');
  const [filter, setFilter] = useState('all');
  const [editing, setEditing] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [agentOpen, setAgentOpen] = useState(false);
  const [petMood, setPetMood] = useState<PetMood>('idle');
  const [newCheckin, setNewCheckin] = useState<NewCheckin | null>(null);
  const [toast, setToast] = useState<{ text: string; tone?: string } | null>(null);
  const [note, setNote] = useState('');
  const [reset, setReset] = useState(false);
  const [running, setRunning] = useState<string | null>(null);
  const [logs, setLogs] = useState<RunRecord[]>([]);
  const [showAccount, setShowAccount] = useState(false);
  const [draftUser, setDraftUser] = useState('');
  const [draftPassword, setDraftPassword] = useState('');
  const checkinForm = useRef<HTMLFormElement>(null);
  const createDirtyRef = useRef(false);
  const toastTimer = useRef<number | undefined>(undefined);
  const runTimer = useRef<number | undefined>(undefined);
  const petMoodTimer = useRef<number | undefined>(undefined);
  const petRestTimer = useRef<number | undefined>(undefined);
  function showPetMood(mood: PetMood, duration = 1600) {
    clearTimeout(petMoodTimer.current); setPetMood(mood);
    if (duration > 0) petMoodTimer.current = window.setTimeout(() => setPetMood('idle'), duration);
  }
  function notify(text: string, tone?: 'info' | 'error') { setToast({ text, tone }); clearTimeout(toastTimer.current); toastTimer.current = window.setTimeout(() => setToast(null), 4500); if (tone === 'error') showPetMood('error', 2200); }
  useEffect(() => { applyTheme(mode); }, [mode]);
  useEffect(() => {
    const restLater = () => { clearTimeout(petRestTimer.current); petRestTimer.current = window.setTimeout(() => showPetMood('rest', 0), 60000); };
    const wake = () => { setPetMood(mood => mood === 'rest' ? 'idle' : mood); restLater(); };
    restLater(); window.addEventListener('pointerdown', wake); window.addEventListener('keydown', wake);
    return () => { window.removeEventListener('pointerdown', wake); window.removeEventListener('keydown', wake); clearTimeout(petRestTimer.current); };
  }, []);
  useEffect(() => () => { clearTimeout(toastTimer.current); clearTimeout(runTimer.current); clearTimeout(petMoodTimer.current); clearTimeout(petRestTimer.current); }, []);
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
    localStorage.setItem(KEY, JSON.stringify(next));
    taskRef.current = next; setTasks(next);
  }
  function closeCreate() { setCreating(false); createDirtyRef.current = false; setNewCheckin(null); }
  async function addTask(kind: TaskKind, target?: string, binding?: DailyBinding, plan?: TaskCreatePlan) {
    const picked = kind === 'zepp-step' ? plan?.account_ids ?? ['acc-1'] : [''];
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
  function run(input: TaskConfig | TaskConfig[]) {
    if (running) return;
    const queue = Array.isArray(input) ? input : [input];
    if (!queue.length) return;
    notify('正在演示执行 ' + queue.length + ' 项任务');
    function execute(index: number) {
      const task = queue[index];
      setRunning(task.id);
      runTimer.current = window.setTimeout(() => {
      const record: RunRecord = { id: crypto.randomUUID(), task_id: task.id, task_name: task.name, time: new Date().toLocaleString('sv-SE'), trigger: '手动', success: 1, failed: 0,
        results: [{ user: '演示账号', success: true, step: 18962, cloud_step: 18962, device: '本机', message: '原型模拟执行完成', elapsed_ms: 800, from_cache: false }] };
        setLogs(items => [record, ...items]);
        if (index + 1 < queue.length) execute(index + 1);
        else { setRunning(null); showPetMood('success', 1800); notify('演示执行完成，可在执行日志查看'); }
      }, 800);
    }
    execute(0);
  }
  const status: Status = { next_run: tasks.filter(t => t.enabled).map(timeStatus)[0]?.next_run || '', tasks: tasks.map(timeStatus), last: null, binding: null, running: null, unverified: [], config_notes: [], config_readonly: false };
  const filters = [['all','全部'],['local','本地'],['cloud','云端'],['paused','已暂停'],['problem','需处理']];
  function include(t: TaskConfig, f: string) { return f === 'all' || f === 'local' && !t.cloud || f === 'cloud' && t.cloud || f === 'paused' && !t.enabled; }
  const visible = tasks.filter(t => include(t, filter) && (t.name + (t.kind === 'zepp-step' ? accounts.find(a => a.id === t.account_id)?.user : t.kind)).toLowerCase().includes(query.trim().toLowerCase()));
  const selected = tasks.find(t => t.id === editing);
  return <div className="app">
    <header className="topbar"><div className="topbar-inner shell-width">
      <div className="brand"><img className="brand-mark" src={'data:image/svg+xml,' + encodeURIComponent(logo)} alt=""/><span>TimerBox</span></div>
      <nav className="workspace-nav" aria-label="主导航">{VIEWS.map(({ id, label, icon: Icon }) => <button key={id} aria-current={view === id ? 'page' : undefined} onClick={() => id === 'settings' ? setNote('本次设计稿聚焦任务创建、编辑和保存。设置页暂沿用正式软件。') : setView(id)}><Icon size={17}/>{label}</button>)}</nav>
      <div className="topbar-right"><button className="btn btn-ghost btn-sm cloud-entry" onClick={() => setNote('此设计稿使用本地演示数据，云端入口保留当前位置。AgentRouter 云端入口继续隐藏。')}><Cloud size={15}/>云端</button>
        <div className="theme-switch" role="group" aria-label="界面主题">{THEME_MODES.map(m => { const Icon = THEME_ICONS[m]; return <button key={m} aria-pressed={mode === m} title={MODE_HINT[m]} onClick={() => setMode(m)}><Icon size={14}/><span>{MODE_LABEL[m]}</span></button>; })}</div>
      </div>
    </div></header>
    <main className="app-main"><div className="shell-width workspace">
      <section id="view-plan" hidden={view !== 'plan'} aria-label="任务计划">
        <div className="page-head"><div className="plan-title"><h1>任务计划</h1><time>{new Date().toLocaleDateString('zh-CN',{ month:'long', day:'numeric', weekday:'long' })}</time></div><div className="page-actions">
          <button className="btn btn-ghost" disabled={!!running || !tasks.some(t => t.enabled && !t.cloud)} onClick={() => run(tasks.filter(t => t.enabled && !t.cloud))}><Play size={15}/>执行本机任务</button>
          <button className="btn btn-primary" onClick={() => { createDirtyRef.current = false; setCreating(true); }}><Plus size={16}/>新建任务</button>
        </div></div>
        <div className="schedule-pet-anchor"><ScheduleOverview tasks={tasks} remote={[]} device={null} cloudData={new Map()} status={status} last={null} onLocate={key => { const match = tasks.find(t => key.endsWith(t.id)); if (match) openTask(match.id); }}/><FloatingPet anchored mood={petMood} onActivity={() => { if (petMood === 'rest') setPetMood('idle'); }} onOpen={() => { showPetMood('click', 420); window.setTimeout(() => { setAgentOpen(true); setPetMood('idle'); }, 420); }}/></div>
        <div className="task-list-toolbar"><div className="task-filter" role="group" aria-label="任务筛选">{filters.map(([f,label]) => <button key={f} aria-pressed={filter === f} data-count={tasks.filter(t => include(t,f)).length} onClick={() => setFilter(f)}>{label}</button>)}</div>
          <label className="task-search"><Search size={15}/><input type="search" aria-label="搜索任务或账号" placeholder="搜索任务或账号" value={query} onChange={e => setQuery(e.target.value)}/></label></div>
        <div className="plan-workspace"><div className="panel task-list">
          {visible.length > 0 && <div className="task-column-head" aria-hidden="true"><span>任务 / 账号</span><span>下次执行 / 计划</span><span>状态 / 最近结果</span><span>操作</span></div>}
          {visible.map(task => <div key={task.id} onClickCapture={e => {
            // Keep the real TaskCard row; its editor entry opens the proposed save-based drawer.
            if ((e.target as HTMLElement).closest('.task-name,.task-meta,.expand-task,.task-result')) { e.stopPropagation(); openTask(task.id); }
            if ((e.target as HTMLElement).closest('.task-actions .btn') && task.kind !== 'zepp-step') { e.stopPropagation(); run(task); }
          }}><TaskCard task={task} tasks={tasks} accounts={accounts} templates={templates} status={timeStatus(task)} record={logs.find(l => l.task_id === task.id)} running={!!running} runningTaskId={running}
            onChange={patch => { void persist(taskRef.current.map(t => t.id === task.id ? { ...t, ...patch } : t)).then(() => notify('任务设置已保存')).catch(() => notify('保存失败，请重试', 'error')); }}
            onCommit={async () => true} onChangeSchedule={() => {}} onRun={() => run(task)} onRemove={() => {}} onNotify={notify}/></div>)}
          {!visible.length && <div className="empty"><Search size={24}/><strong>没有符合筛选条件的任务</strong><button className="btn btn-ghost btn-sm" onClick={() => { setQuery(''); setFilter('all'); }}>显示全部任务</button></div>}
        </div></div>
      </section>
      <AccountsView active={view === 'accounts'} accounts={accounts} tasks={tasks} onViewTask={openTask} showAdd={showAccount} onOpenAdd={() => setShowAccount(true)} onAddDaily={() => notify('请让盒仔玥玥帮你创建任务')} onAddWebsite={() => notify('本次设计稿暂不演示添加站点')} onCloseAdd={() => { setShowAccount(false); setDraftPassword(''); }} draftUser={draftUser} draftPassword={draftPassword} onDraftUser={setDraftUser} onDraftPassword={setDraftPassword}
        onAdd={() => { if (!draftUser.trim()) return; setAccounts(a => [...a, { id: crypto.randomUUID(), user: draftUser, password: '', enabled: true }]); setDraftUser(''); setDraftPassword(''); setShowAccount(false); notify('演示账号已添加'); }}
        onSavePassword={() => notify('设计稿不保存账号密码')} onToggle={(user, enabled) => { setAccounts(a => a.map(x => x.user === user ? { ...x, enabled } : x)); notify('账号状态已更新'); }} onRemove={() => notify('本次设计稿暂不演示移除账号')} confirmRemove={null}/>
      <LogsView active={view === 'logs'} logs={logs} last={logs[0] || null} tasks={tasks} onViewTask={openTask} onClear={() => { setLogs([]); notify('演示日志已清空'); }}/>
    </div></main>
    <footer className="app-footer"><div className="footer-inner shell-width"><span className="footer-status"><Clock3 size={14}/>{tasks.filter(t => t.enabled).length} 项定时计划 · {accounts.filter(a => a.enabled).length} 个已启用账号</span><div className="footer-actions">
      <span className="prototype-meta">交互设计稿 · 演示数据</span><button className="footer-button" onClick={() => setReset(true)}><RotateCcw size={14}/>重置演示</button><button className="footer-button" onClick={() => setView('logs')}><FileText size={14}/>日志文件</button></div></div></footer>
    {creating && <TaskCreateModal accounts={accounts} tasks={tasks} templates={templates} onTemplates={() => {}} newCheckin={newCheckin} onNewCheckin={setNewCheckin} onAddTask={addTask} onReload={async () => {}} onCreateCheckin={async plan => { await addTask('site-checkin', undefined, undefined, plan); }} onClose={closeCreate} onNotify={notify} checkinForm={checkinForm}/>}
    {view !== 'plan' && <FloatingPet mood={petMood} onActivity={() => { if (petMood === 'rest') setPetMood('idle'); }} onOpen={() => { showPetMood('click', 420); window.setTimeout(() => { setAgentOpen(true); setPetMood('idle'); }, 420); }}/>}
    {agentOpen && <AgentPanel tasks={tasks} accounts={accounts} onClose={() => setAgentOpen(false)} onOpenTask={id => { setAgentOpen(false); if (id) openTask(id); }} onCreate={async draft => {
      await addTask('zepp-step', undefined, undefined, { name: draft.name, schedule: { times: [draft.time], weekdays: draft.weekdays, jitter_mins: 10 }, account_ids: [draft.accountId] });
    }} onNotify={notify}/>}
    {selected && <Editor key={selected.id} task={selected} accounts={accounts} close={() => setEditing(null)} save={async value => { await persist(taskRef.current.map(t => t.id === value.id ? value : t)); notify('已保存，新的计划已生效'); }} remove={() => { void persist(taskRef.current.filter(t => t.id !== selected.id)).then(() => { setEditing(null); notify('任务已删除'); }).catch(() => notify('删除失败，请重试','error')); }}/ >}
    {note && <BaseDialog className="prototype-confirm" aria-label="设计稿范围" onDismiss={() => setNote('')}><h2>交互设计稿</h2><p>{note}</p><div className="modal-actions"><button className="btn btn-primary" onClick={() => setNote('')}>知道了</button></div></BaseDialog>}
    {reset && <BaseDialog className="prototype-confirm" aria-label="重置演示" onDismiss={() => setReset(false)}><h2>恢复初始演示数据？</h2><p>此设计稿中保存的任务修改会被清除。</p><div className="modal-actions"><button className="btn btn-ghost" onClick={() => setReset(false)}>取消</button><button className="btn btn-primary" onClick={() => { void persist(structuredClone(initial)).then(() => { setReset(false); setAccounts(sampleAccounts); setLogs([]); setFilter('all'); setQuery(''); notify('已恢复初始演示数据'); }).catch(() => notify('重置失败，请重试', 'error')); }}>恢复初始数据</button></div></BaseDialog>}
    {toast && !editing && <div className="prototype-toast" role={toast.tone === 'error' ? 'alert' : 'status'}><Check size={16}/>{toast.text}<button className="icon-btn" aria-label="关闭提示" onClick={() => setToast(null)}><X size={14}/></button></div>}
  </div>;
}
createRoot(document.getElementById('root')!).render(<PreviewApp/>);

