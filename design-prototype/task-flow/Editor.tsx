import { useEffect, useRef, useState } from 'react';
import { Check, Trash2 } from 'lucide-react';
import PlanDrawer from '../../src/TaskCard/PlanDrawer';
import BaseDialog from '../../src/BaseDialog';
import ZeppFields from '../../src/TaskCard/ZeppFields';
import { TimeEditor } from '../../src/TimePicker';
import { parseTimes, previewSchedule } from '../../src/timeEditor';
import { STEP_LIMIT } from '../../src/normalize';
import { KIND_LABEL, maskUser, type Account, type TaskConfig } from '../../src/api';

export function LeaveDialog({ cancel, discard, save }: { cancel: () => void; discard: () => void; save?: () => void }) {
  return <BaseDialog className="prototype-confirm" aria-label="尚有未保存的修改" onDismiss={cancel}
    onKeyDownCapture={e => { if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); cancel(); } else if (e.key === 'Tab') e.stopPropagation(); }}>
    <h2>尚有未保存的修改</h2><p>保存后，新的设置才会生效。</p>
    <div className="modal-actions"><button className="btn btn-ghost" onClick={cancel}>继续编辑</button>
      <button className="btn btn-ghost" onClick={discard}>放弃修改</button>
      {save && <button className="btn btn-primary" onClick={save}>保存并关闭</button>}</div>
  </BaseDialog>;
}

export default function Editor({ task, accounts, save, close, remove }: { task: TaskConfig; accounts: Account[]; save: (t: TaskConfig) => Promise<void>; close: () => void; remove: () => void }) {
  const [draft, setDraft] = useState(() => structuredClone(task));
  const [baseline, setBaseline] = useState(() => JSON.stringify(task));
  const [times, setTimes] = useState(task.schedule.times.join(' '));
  const [busy, setBusy] = useState(false);
  const saving = useRef(false);
  const [saved, setSaved] = useState(false);
  const [error, setError] = useState('');
  const [leave, setLeave] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const parsed = parseTimes(times);
  const candidate = { ...draft, schedule: { ...draft.schedule, times: parsed.times } };
  const dirty = JSON.stringify(candidate) !== baseline || !!parsed.error;
  const next = previewSchedule(candidate.schedule, new Date());
  useEffect(() => {
    const guard = (e: BeforeUnloadEvent) => { if (dirty) { e.preventDefault(); e.returnValue = ''; } };
    window.addEventListener('beforeunload', guard);
    return () => window.removeEventListener('beforeunload', guard);
  }, [dirty]);
  function patch(value: object) { setSaved(false); setError(''); setDraft(t => ({ ...t, ...value })); }
  function dismiss() { if (saving.current) return; if (dirty) setLeave(true); else close(); }
  async function commit(exit = false) {
    if (saving.current) return;
    setLeave(false);
    const invalid = !draft.name.trim() ? '请填写任务名称' : parsed.error || (!parsed.times.length ? '请至少设置一个执行时点' : '') ||
      (!draft.schedule.weekdays.length ? '请至少选择一天' : '') ||
      (draft.kind === 'zepp-step' && (draft.min_step > draft.max_step || draft.min_step < 0 || draft.max_step > STEP_LIMIT) ? '步数范围需在 0–100000 之间，最小值不能大于最大值' : '');
    if (invalid) { setError(invalid); return; }
    saving.current = true; setBusy(true); setError('');
    const value = { ...candidate, name: candidate.name.trim() };
    try { await save(value); setDraft(value); setTimes(value.schedule.times.join(' ')); setBaseline(JSON.stringify(value)); setSaved(true); if (exit) close(); }
    catch { setError('保存失败，修改仍然保留，请重试。'); }
    finally { saving.current = false; setBusy(false); }
  }
  return <>
    <PlanDrawer title="任务详情" close={dismiss}>
      <h3>{task.name}</h3><p className="hint">{KIND_LABEL[task.kind]} · {task.cloud ? '云端执行' : '本地执行'}</p>
      <form onSubmit={e => { e.preventDefault(); void commit(); }}>
        <fieldset disabled={busy} className="task-body">
          <div className="drawer-actions"><label className="switch"><input type="checkbox" role="switch" aria-label="启用计划" checked={draft.enabled} onChange={e => patch({ enabled: e.target.checked })}/><span className="track" /></label>
            <span>{draft.enabled ? '启用计划' : '已暂停'}</span><button type="button" className="btn btn-sm btn-danger" onClick={() => setDeleting(true)}><Trash2 size={14}/>删除任务</button></div>
          <label className="field"><span>任务名称</span><input className="drawer-name" aria-label="任务名称" maxLength={100} value={draft.name} onChange={e => patch({ name: e.target.value })}/></label>
          <p className="hint">{next ? '下次计划 ' + next.day + ' ' + next.time + ' · 随机延后 0–' + next.delay + ' 分钟' : '请补全执行时间'}</p>
          <div className="field"><span>执行时间</span><TimeEditor required value={times} onInput={v => { setTimes(v); setSaved(false); }} onChange={v => { setTimes(v.join(' ')); setSaved(false); }}/></div>
          <div className="field"><span>生效星期</span><div className="week-row">{['日','一','二','三','四','五','六'].map((label, day) => <button key={day} type="button" className="week-pill" aria-label={'周' + label} aria-pressed={draft.schedule.weekdays.includes(day)} onClick={() => patch({ schedule: { ...draft.schedule, weekdays: draft.schedule.weekdays.includes(day) ? draft.schedule.weekdays.filter(d => d !== day) : [...draft.schedule.weekdays, day].sort() } })}>{label}</button>)}</div></div>
          {draft.kind === 'zepp-step' ? <>
            <label className="field"><span>执行账号</span><select aria-label="执行账号" value={draft.account_id} onChange={e => patch({ account_id: e.target.value })}>{accounts.map(a => <option key={a.id} value={a.id}>{maskUser(a.user)}</option>)}</select></label>
            <ZeppFields spec={draft} schedule={draft.schedule} onChange={patch} onCommit={() => {}} onChangeSchedule={v => patch({ schedule: { ...draft.schedule, ...v } })}/>
          </> : <label className="field"><span>随机延迟上限</span><select value={draft.schedule.jitter_mins} onChange={e => patch({ schedule: { ...draft.schedule, jitter_mins: Number(e.target.value) } })}>{[0,5,10,15,30].map(n => <option key={n} value={n}>{n ? n + ' 分钟' : '准点'}</option>)}</select></label>}
        </fieldset>
        {error && <p className="prototype-error prototype-save-error" role="alert">{error}</p>}
        <div className="prototype-save"><span role="status" className={saved && !dirty ? 'ok' : ''}>{busy ? '正在保存…' : dirty ? '有未保存的修改' : saved ? <><Check size={13}/> 已保存</> : '已保存'}</span>
          <button type="button" className="btn btn-ghost" disabled={busy} onClick={dismiss}>{dirty ? '取消' : '关闭'}</button>
          <button className="btn btn-primary" disabled={busy || !dirty}>{busy ? '保存中…' : '保存修改'}</button></div>
      </form>
    </PlanDrawer>
    {leave && <LeaveDialog cancel={() => setLeave(false)} discard={close} save={() => void commit(true)}/>}
    {deleting && <BaseDialog className="prototype-confirm" aria-label="删除任务确认" onDismiss={() => setDeleting(false)}><h2>删除这项任务？</h2><p>「{task.name}」将从此设计稿中移除。</p><div className="modal-actions"><button className="btn btn-ghost" onClick={() => setDeleting(false)}>取消</button><button className="btn btn-danger" onClick={remove}>删除任务</button></div></BaseDialog>}
  </>;
}

