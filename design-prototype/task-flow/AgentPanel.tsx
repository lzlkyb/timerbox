import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { ArrowDown, ArrowUp, ArrowRight, CalendarClock, Check, ChevronRight, CircleAlert, Copy, Ellipsis, FileClock, ListChecks, Pencil, Plus, Square, X } from 'lucide-react';
import type { Account, TaskConfig } from '../../src/api';
import type { AgentPage, AgentResultCard, AgentStep, PetState } from '../../src/api/agent';
import PlanCard, { type PlanPhase } from '../../src/agent/PlanCard';
import type { PlanLike } from '../../src/agent/types';
import { loadLocalPreferences, saveLocalPreferences, subscribeLocalAgentStorage } from '../../src/agent/localPreferences';
import { socialReaction } from '../../src/agent/companionInteraction';
import { dispatch } from './petStore';
import type { AnyTurn, MockRuntime } from './mockRuntime';
import Yue from './Yue';
import '../../src/agent/agent.css';
import '../../src/agent/agent-upgrade.css';
import '../../src/agent/timeline.css';
import './yue.css';

type Turn = { id: number; text: string; reply?: AnyTurn; plan?: PlanLike; phase?: PlanPhase; steps?: AgentStep[]; receipt?: AnyTurn; dismissed?: boolean };
type Props = {
  open: boolean; notice: React.ReactNode; page: string; runtime: MockRuntime; accounts: Account[]; tasks: TaskConfig[]; collapsed: boolean; reduce: boolean;
  onOpenSettings: () => void; onClose: () => void; onOpenTask: (id: string) => void; onOpenLogs: () => void; onNotify: (message: string) => void;
};
const names: Record<string, string> = { plan: '任务计划', logs: '执行日志', accounts: '账号', settings: '设置', cloud: '云端', membership: '会员', admin: '管理' };
const pet = (type: 'enter' | 'leave', state: PetState) => dispatch({ type, state, now: Date.now() });
const question = ['查看今天的安排', '看看今天的执行安排', CalendarClock] as const;
const logs = ['检查运行记录', '解释最近的失败记录', FileClock] as const;
const create = ['创建刷步任务', '帮我创建一个刷步任务', Plus] as const;

// 体验稿单独编排消息和差异回执；创建、执行继续走客户端的原生计划卡。
export default function AgentPanel({ open, notice, page, runtime, accounts, tasks, collapsed, reduce, onOpenSettings, onClose, onOpenTask, onOpenLogs, onNotify }: Props) {
  const [entries, setEntries] = useState<Turn[]>([]);
  const [input, setInput] = useState('');
  const [busy, setBusy] = useState<'' | 'send' | 'confirm'>('');
  const [more, setMore] = useState(false);
  const [prefs, setPrefs] = useState(loadLocalPreferences);
  useEffect(() => subscribeLocalAgentStorage(() => setPrefs(loadLocalPreferences())), []);
  const [social, setSocial] = useState('');
  const lastMode = useRef<'natural' | 'lively'>('natural');
  const [showLatest, setLatest] = useState(false);
  const [target, setTarget] = useState<string | undefined | null>();
  const [width, setWidth] = useState(window.innerWidth);
  const [typing, setTyping] = useState(false);
  const [scenario, setScenario] = useState(runtime.scenario);
  const body = useRef<HTMLDivElement>(null);
  const editor = useRef<HTMLTextAreaElement>(null);
  const panel = useRef<HTMLElement>(null);
  const follow = useRef(true);
  const seq = useRef(0);
  const session = useRef(0);
  const composing = useRef(false);
  const pending = useRef<AbortController | null>(null);
  const confirming = useRef(false);
  const listen = useRef<number>(0);
  const speaking = useRef<number>(0);
  const docked = width - (collapsed ? 56 : 200) >= 880;
  const current = tasks.find(t => t.id === target);
  const prompts = page === 'plan' ? [question, create] : [logs, question];
  const draft = entries.find(e => e.phase === 'open');
  const lastUpdate = entries.filter(e => e.plan?.tool === 'task.update' && (e.phase === 'succeeded' || e.phase === 'uncertain')).at(-1);
  const update = (id: number, patch: Partial<Turn>) => setEntries(all => all.map(item => item.id === id ? { ...item, ...patch } : item));
  function latest() {
    follow.current = true; setLatest(false);
    if (body.current) body.current.scrollTop = body.current.scrollHeight;
  }
  function quiet() {
    clearTimeout(listen.current); clearTimeout(speaking.current);
    setTyping(false); setSocial(''); pet('leave', 'listening'); pet('leave', 'speaking');
  }
  function close() {
    composing.current = false; quiet(); setMore(false); onClose();
  }
  useLayoutEffect(() => {
    if (!open) return;
    composing.current = false; setMore(false);
    editor.current?.focus(); latest();
    const resize = () => setWidth(window.innerWidth);
    resize(); window.addEventListener('resize', resize);
    return () => window.removeEventListener('resize', resize);
  }, [open]);
  useEffect(() => {
    if (!open) return;
    const key = (e: KeyboardEvent) => {
      if (e.isComposing || composing.current || document.querySelector('dialog[open]')) return;
      if (e.key === 'Escape') { if (more) { setMore(false); editor.current?.focus(); } else if (!docked || panel.current?.contains(document.activeElement)) close(); }
      if (e.key !== 'Tab' || docked) return;
      const controls = [...panel.current!.querySelectorAll<HTMLElement>('button:enabled, textarea, input:enabled, select')].filter(n => n.getClientRects().length);
      const end = controls.at(-1);
      if (document.activeElement === (e.shiftKey ? controls[0] : end)) { e.preventDefault(); (e.shiftKey ? end : controls[0])?.focus(); }
    };
    window.addEventListener('keydown', key);
    return () => window.removeEventListener('keydown', key);
  });
  useLayoutEffect(() => {
    const el = editor.current;
    if (el) { el.style.height = 'auto'; el.style.height = Math.min(el.scrollHeight, 110) + 'px'; }
  }, [input, open, width]);
  useLayoutEffect(() => { if (follow.current) latest(); else setLatest(true); }, [entries, busy]);
  function edit(value: string) {
    setInput(value); quiet();
    if (!value || busy) return;
    pet('enter', 'listening'); setTyping(true);
    listen.current = window.setTimeout(quiet, 2200);
  }
  async function ask(raw: string, selectedId = target, slot?: string, text = raw) {
    if (busy || pending.current || confirming.current || !raw.trim() || composing.current) return;
    const previous = entries.at(-1)?.reply;
    if (!slot && previous?.retryText && previous.selectedId === selectedId && previous.choices?.includes(raw.trim())) {
      slot = raw.trim(); raw = previous.retryText;
    }
    quiet(); latest(); setMore(false); editor.current?.focus();
    if (text === input) setInput('');
    const id = ++seq.current;
    const friendly = socialReaction(raw);
    const controller = new AbortController();
    pending.current = controller;
    setEntries(all => [...all, { id, text: text.trim() }]);
    setBusy('send'); pet('leave', 'concern');
    const delay = window.setTimeout(() => pet('enter', 'thinking'), 350);
    try {
      const reply: AnyTurn = friendly ? { mode: 'local', outcome: 'answered', reply: friendly === 'thanks' ? '嘿嘿，能帮上忙就好。' : friendly === 'bye' ? '下次见呀。' : '晚安呀，明天见。' }
        : await runtime.send({ sessionId: 'demo-' + session.current, text: raw.trim(), page: page as AgentPage, selectedId, slot, signal: controller.signal });
      if (controller.signal.aborted) return;
      const plan = reply.plan;
      if (plan && draft?.plan && draft.plan.id !== plan.id) void runtime.cancel(draft.plan.id);
      if (reply.selectedId) setTarget(reply.selectedId);
      else if (reply.results?.[0]?.tool === 'task.list') setTarget(null);
      setEntries(all => all.map(item => {
        if (item.id === id) return { ...item, reply, plan, phase: plan ? 'open' : undefined };
        if (item.phase !== 'open') return item;
        if (reply.outcome === 'cancelled') return { ...item, phase: 'cancelled' };
        if (!plan) return item;
        // 同一计划只保留一个可确认版本，放在最近一次修订之后。
        return item.plan?.id === plan.id ? { ...item, plan: undefined, phase: undefined } : { ...item, phase: 'cancelled' };
      }));
      if (friendly) setSocial(friendly);
      if (plan || reply.outcome === 'cancelled') { pet('leave', 'waitConfirm'); if (reply.outcome === 'awaiting_confirm') pet('enter', 'waitConfirm'); }
      if (!panel.current) return;
      if (reply.results?.some(c => c.rows.some(r => r.tone === 'danger'))) pet('enter', 'concern');
      else { pet('enter', 'speaking'); speaking.current = window.setTimeout(quiet, 1500); }
    } catch {
      update(id, { reply: { mode: 'local', outcome: 'answered', reply: controller.signal.aborted ? '已停止。' : '没能读取演示数据，请再试一次。' } });
    } finally {
      clearTimeout(delay); pet('leave', 'thinking'); pending.current = null; setBusy('');
    }
  }
  function cancel(entry: Turn) {
    if (busy || !entry.plan) return;
    void runtime.cancel(entry.plan.id); update(entry.id, { phase: 'cancelled' }); pet('leave', 'waitConfirm');
  }
  async function confirm(entry: Turn) {
    // 同一轮事件里连续点击时，React 可能还没渲染禁用状态。
    if (busy || confirming.current || entry.phase !== 'open' || !entry.plan) return;
    confirming.current = true;
    quiet(); latest(); editor.current?.focus(); setBusy('confirm'); update(entry.id, { phase: 'running' });
    pet('leave', 'waitConfirm'); pet('enter', 'executing');
    let receipt: AnyTurn;
    try { receipt = await runtime.confirm(entry.plan.id, steps => update(entry.id, { steps })); }
    catch { receipt = { mode: 'local', outcome: 'uncertain', reply: '还没查到结果，请先查看任务，避免重复提交。' }; }
    const ok = receipt.outcome === 'success';
    update(entry.id, { receipt, phase: ok ? 'succeeded' : receipt.outcome === 'failed' ? 'failed' : 'uncertain' });
    confirming.current = false;
    pet('leave', 'executing'); setBusy('');
    if (ok) dispatch({ type: 'result', ok, now: Date.now() }); else pet('enter', 'concern');
  }
  function pick(taskId: string, text?: string) {
    setTarget(taskId); editor.current?.focus();
    if (text) void ask(text, taskId, undefined, tasks.find(t => t.id === taskId)?.name || text);
  }
  function result(entry: Turn, card: AgentResultCard) {
    const alert = !entry.dismissed && card.rows.some(row => row.tone === 'danger');
    return <div key={card.title} className={'agent-result-card' + (alert ? ' agent-alert-card' : '')}>
      <div className="agent-card-label"><span><ListChecks size={15}/>{card.title}</span><small>{card.fetchedAt}</small></div>
      {card.rows.map((row, i) => row.id && ['task.list','task.get'].includes(card.tool)
        ? <div key={i} className="yue-row"><button className="agent-task-row" disabled={!!busy} aria-pressed={target === row.id} onClick={() => pick(row.id!, entry === entries.at(-1) ? entry.reply?.retryText : undefined)}>
          <span><strong>{row.title}</strong><small>{row.subtitle}</small></span><b>{row.value}</b></button>
          <button className="icon-btn" title="查看任务" aria-label={'查看任务：' + row.title} disabled={!!busy} onClick={() => onOpenTask(row.id!)}><ChevronRight size={15}/></button></div>
        : <div key={i} className={'agent-fact is-' + row.tone}><span>{row.title}</span><strong>{row.value}</strong>{row.subtitle && <small>{row.subtitle}</small>}</div>)}
      {card.note && card.tool !== 'task.list' && <p className="agent-card-note">{card.note}</p>}
      {alert && <div className="agent-card-footer"><button className="agent-text-button" onClick={onOpenLogs}>查看执行记录</button>
        <button className="btn btn-ghost btn-sm" onClick={() => { update(entry.id, { dismissed: true }); pet('leave', 'concern'); }}>稍后处理</button></div>}
    </div>;
  }
  function renderPlan(entry: Turn) {
    const { plan, phase, steps, receipt } = entry;
    if (!plan || !phase) return null;
    if (plan.tool !== 'task.update') return <>
      <PlanCard plan={plan} phase={phase} steps={steps} runtime={runtime} accounts={accounts} onPlan={plan => update(entry.id, { plan })}
        onConfirm={() => void confirm(entry)} onCancel={() => cancel(entry)} onLocate={onOpenTask} onExpire={() => update(entry.id, { phase: 'expired' })}/>
      {receipt && <><p className="agent-state-line">{phase === 'succeeded' ? '已完成 · 结果已核对' : phase === 'failed' ? '执行未确认 · 未自动重试' : '结果待核对'}</p>
        {phase !== 'succeeded' && <p>{receipt.reply}</p>}{receipt.results?.map(card => result(entry, card))}</>}
    </>;
    const taskId = (plan.args as { taskId: string }).taskId;
    const undo = plan.goal.startsWith('撤销对');
    const ok = phase === 'succeeded';
    return <section className={'yue-plan agent-plan-card' + (receipt ? ' agent-result-card' : '')} data-phase={phase} data-id={plan.id}>
      <div className="yue-label">{receipt ? ok ? <><Check size={15}/>修改结果 · 已核对</> : <><CircleAlert size={15}/>{phase === 'failed' ? '未保存' : '结果待核对'}</> : phase === 'cancelled' ? '已取消' : undo ? '撤销修改' : '修改计划 · 可撤销'}</div>
      <strong>{plan.target}</strong>
      {receipt ? <><p>{receipt.reply}</p>{ok && <small>{receipt.results?.[0]?.rows[0]?.value}</small>}
        <div className="yue-actions"><button className="btn btn-ghost btn-sm" disabled={!!busy} onClick={() => onOpenTask(taskId)}>查看任务</button>
          {ok && !undo && lastUpdate === entry && !draft && <button className="agent-text-button" disabled={!!busy} onClick={() => void ask('撤销上一次修改')}>撤销这次修改</button>}</div></>
        : phase !== 'cancelled' && <>{plan.changes.map(change => <div className="yue-change" key={change.field} data-field={change.field}><small>{change.label}</small><span>{change.before}</span><ArrowRight size={14}/><b>{change.after}</b></div>)}
          <small>{plan.impact}</small>
          {phase === 'open' ? <div className="yue-actions"><button className="btn btn-ghost btn-sm" disabled={!!busy} onClick={() => cancel(entry)}>先不改</button><button disabled={!!busy} className="btn btn-primary btn-sm" onClick={() => void confirm(entry)}>{undo ? '确认撤销' : '保存修改'}</button></div>
            : <p role="status">{steps?.find(s => s.state === 'active')?.title || '正在核对'}…</p>}</>}
    </section>;
  }
  if (!open) return null;
  const portrait = <span className="yue-face"><Yue paused={reduce} portrait social={social}/></span>;
  return <div className={'agent-overlay yue-overlay' + (docked ? ' is-docked' : '')} onClick={close}>
    <aside ref={panel} className="agent-panel yue-panel" role="dialog" aria-modal={!docked} aria-labelledby="agent-title" onClick={e => { e.stopPropagation(); if (more) setMore(false); }}>
      <header className="yue-head">
        {!!entries.length && portrait}<h2 id="agent-title">盒仔玥玥</h2>
        {target !== null && <button className="yue-context" disabled={!!busy || !!draft} title={draft ? '请先处理当前草稿' : '移除上下文'} onClick={() => { setTarget(null); editor.current?.focus(); }}><span>{current?.name ?? names[page]}</span>{!draft && <X size={12}/>}</button>}
        <button className="icon-btn" aria-expanded={more} aria-label="更多选项" onClick={() => setMore(!more)}><Ellipsis size={18}/></button>
        <button className="icon-btn" aria-label="关闭盒仔玥玥" onClick={close}><X size={17}/></button>
      </header>
      {more && <div className="yue-options" onClick={e => e.stopPropagation()}>
        <b>本地规则 · 演示数据</b><small>密码、令牌和完整日志不会发送。</small>
        <button aria-label="安静陪伴" aria-pressed={prefs.companionMode === 'quiet'} onClick={() => {
          if (prefs.companionMode !== 'quiet') lastMode.current = prefs.companionMode;
          saveLocalPreferences({ companionMode: prefs.companionMode === 'quiet' ? lastMode.current : 'quiet' });
        }}>安静陪伴{prefs.companionMode === 'quiet' && <Check size={14}/>}</button>
        <button aria-pressed={prefs.proactiveReminders} onClick={() => saveLocalPreferences({ proactiveReminders: !prefs.proactiveReminders })}>主动提醒{prefs.proactiveReminders && <Check size={14}/>}</button>
        <button onClick={onOpenSettings}>模型设置</button>
        <label>修改任务演示<select disabled={!!busy} value={scenario} onChange={e => { runtime.scenario = e.target.value as MockRuntime['scenario']; setScenario(runtime.scenario); }}>
          <option value="normal">正常保存</option><option value="failure">保存失败</option><option value="unknown">回读未知</option></select></label>
        <button disabled={!!busy} onClick={() => { if (draft) cancel(draft); quiet(); pet('leave', 'concern'); session.current++; setTarget(undefined); setInput(''); setMore(false); setEntries([]); editor.current?.focus(); }}>新对话<Plus size={14}/></button>
      </div>}
      <div className="agent-body" ref={body} onScroll={e => { const el = e.currentTarget; follow.current = el.scrollHeight - el.scrollTop - el.clientHeight < 52; if (follow.current) setLatest(false); }}>
        {!entries.length && <div className="agent-welcome yue-intro">{portrait}
          <h3>{page === 'logs' ? '一起看看执行情况？' : '我在呀，想先做点什么？'}</h3>
          <p>可以查安排、改时间，保存前我会先问你。</p>
          <div className="agent-prompts">{prompts.map(([label, text, Icon]) => <button key={label} onClick={() => void ask(text)}><Icon size={17}/><strong>{label}</strong><ChevronRight size={15}/></button>)}</div>
        </div>}
        {entries.map(entry => <div className="agent-turn" key={entry.id}>
          <div className="agent-message agent-message-user"><button className="icon-btn" title="编辑重发" aria-label="编辑重发" onClick={() => { edit(entry.text); editor.current?.focus(); }}><Pencil size={13}/></button><div className="agent-bubble"><p>{entry.text}</p></div></div>
          {!entry.reply && <div className="agent-state-bar is-working" role="status">正在查询…</div>}
          {entry.reply?.reply && <div className="agent-message agent-message-assistant"><div className="agent-bubble"><p>{entry.reply.reply}</p></div>
            <button className="icon-btn" title="复制回答" aria-label="复制回答" onClick={async () => { try { await navigator.clipboard.writeText(entry.reply!.reply!); onNotify('已复制'); } catch { onNotify('请选中文字复制'); } }}><Copy size={13}/></button></div>}
          {entry.reply?.results?.map(card => result(entry, card))}
          {entry === entries.at(-1) && entry.reply?.choices && <div className="yue-choices">{entry.reply.choices.map(time => <button key={time} className="btn btn-ghost btn-sm" onClick={() => void ask(entry.reply!.retryText!, entry.reply!.selectedId, time, '修改 ' + time)}>{time}</button>)}</div>}
          {renderPlan(entry)}
        </div>)}
      </div>
      {notice}
      <div className="yue-compose">
        {showLatest && <button className="btn btn-ghost btn-sm yue-latest" onClick={latest}><ArrowDown size={13}/>回到最新</button>}
        {draft && draft !== entries.at(-1) && <button className="agent-text-button" onClick={() => body.current?.querySelector('[data-phase="open"]')?.scrollIntoView({ block: 'center' })}>查看待确认的草稿</button>}
        <form onSubmit={e => { e.preventDefault(); void ask(input); }}>
          <textarea ref={editor} rows={1} aria-label="向盒仔玥玥提问" value={input} onChange={e => edit(e.target.value)}
            onCompositionStart={() => { composing.current = true; }} onCompositionEnd={() => { composing.current = false; }}
            onKeyDown={e => {
              if (e.key !== 'Enter' || e.shiftKey || composing.current || e.nativeEvent.isComposing || e.keyCode === 229) return;
              e.preventDefault(); void ask(input);
            }} placeholder={busy ? '可以先写下一条…' : draft ? '还想改哪里？直接告诉我' : current ? '想怎么调整这项任务？' : '和玥玥说说…'}/>
          {busy === 'send' ? <button type="button" className="btn btn-ghost" aria-label="停下这一轮" onClick={() => pending.current?.abort()}><Square size={14}/></button>
            : <button className="btn btn-primary" type="submit" aria-label="发送消息" disabled={!input.trim() || !!busy}><ArrowUp size={17}/></button>}
        </form>
        <div className="agent-compose-meta"><span>演示数据{scenario === 'unknown' ? ' · 回读未知' : scenario === 'failure' ? ' · 保存失败' : ''}</span>
          <span className="agent-input-presence">{typing ? '我在听，你慢慢说' : input ? '写好后按 Enter 发送' : 'Shift + Enter 换行'}</span></div>
      </div>
    </aside>
  </div>;
}
