import { useEffect, useMemo, useRef, useState } from 'react';
import { ArrowUp, Bot, Check, ChevronRight, Clock3, MessageCircle, Sparkles, UserRound, X } from 'lucide-react';
import { maskUser, type Account, type Schedule } from '../../src/api';
import { previewSchedule } from '../../src/timeEditor';
import './conversation.css';

type Message = { role: 'assistant' | 'user'; text: string };
export type Draft = { accountId: string; time: string; weekdays: number[]; name: string };
type AiMode = 'model' | 'local';
const weekdayLabels = ['日', '一', '二', '三', '四', '五', '六'];

function parseTime(text: string): string | null {
  const match = text.match(/(\d{1,2}|二十|十一|十二|十|[一二三四五六七八九])(?:[:：](\d{1,2})|[点时](半|[一二三四五六七八九]?分?)?)?/);
  if (!match) return null;
  const chineseHours: Record<string, number> = { 一: 1, 二: 2, 三: 3, 四: 4, 五: 5, 六: 6, 七: 7, 八: 8, 九: 9, 十: 10, 十一: 11, 十二: 12, 二十: 20 };
  const chineseMinutes: Record<string, number> = { 一: 10, 二: 20, 三: 30, 四: 40, 五: 50 };
  let hour = Number(match[1]) || chineseHours[match[1]];
  const minute = Number(match[2]) || (match[3] === '半' ? 30 : chineseMinutes[match[3]?.[0] ?? ''] || 0);
  if (hour < 1 || hour > 24 || minute > 59) return null;
  if (/下午|晚上|傍晚/.test(text) && hour < 12) hour += 12;
  if (/凌晨|早上|上午/.test(text) && hour === 12) hour = 0;
  if (hour > 23) return null;
  return String(hour).padStart(2, '0') + ':' + String(minute).padStart(2, '0');
}

function parseDays(text: string) {
  if (/工作日|周一到周五|星期一到星期五/.test(text)) return [1, 2, 3, 4, 5];
  if (/周末|星期六日/.test(text)) return [0, 6];
  return [0, 1, 2, 3, 4, 5, 6];
}

export default function ConversationCreate({ accounts, onClose, onCreate, embedded = false }: {
  accounts: Account[];
  onClose: () => void;
  onCreate: (draft: Draft) => Promise<void>;
  embedded?: boolean;
}) {
  const enabled = accounts.filter(account => account.enabled);
  const [messages, setMessages] = useState<Message[]>([{ role: 'assistant', text: '你好，我可以帮你把任务描述整理成可检查的草稿。先说说你想做什么。' }]);
  const [input, setInput] = useState('');
  const [draft, setDraft] = useState<Draft | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [aiMode, setAiMode] = useState<AiMode>('model');
  const [aiThinking, setAiThinking] = useState(false);
  const [showAiInfo, setShowAiInfo] = useState(false);
  const [createdDraft, setCreatedDraft] = useState<Draft | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const aiTimer = useRef<number | undefined>(undefined);
  const schedule: Schedule | null = draft ? { times: [draft.time], weekdays: draft.weekdays, jitter_mins: 10 } : null;
  const next = useMemo(() => schedule && previewSchedule(schedule, new Date()), [schedule]);
  useEffect(() => () => window.clearTimeout(aiTimer.current), []);

  function analyze(value: string) {
    const sourceHint = aiMode === 'model' ? 'AI 已提取任务类型、时间和重复条件。' : 'AI 暂不可用，已用本地规则提取常见格式。';
    if (/刷步|步数/.test(value)) {
      if (/明天|一次|只跑一次|单次|节假日|法定工作日/.test(value)) {
        setDraft(null);
        setMessages(items => [...items, { role: 'assistant', text: sourceHint + '当前任务计划只支持按星期重复的时间表，这个描述还不能创建。你可以改成每天、工作日或周末定时刷步。' }]);
        return;
      }
      const time = parseTime(value);
      if (!time) {
        const chosen = /备用|第二个|2号/.test(value) ? enabled[1] : /主账号|主号|第一个|1号/.test(value) ? enabled[0] : null;
        setDraft({ accountId: chosen?.id ?? '', time: '', weekdays: parseDays(value), name: '定时刷步' });
        setMessages(items => [...items, { role: 'assistant', text: sourceHint + '你希望几点执行？请给我一个时间，例如早上 8:30。' }]);
        return;
      }
      const chosen = /备用|第二个|2号/.test(value) ? enabled[1] : /主账号|主号|第一个|1号/.test(value) ? enabled[0] : null;
      if (chosen) {
        setDraft({ accountId: chosen.id, time, weekdays: parseDays(value), name: '定时刷步' });
        setMessages(items => [...items, { role: 'assistant', text: sourceHint + '我整理了一份刷步任务草稿。请检查账号、执行时间和星期，确认后才会保存并启用。' }]);
      } else {
        setDraft({ accountId: '', time, weekdays: parseDays(value), name: '定时刷步' });
        setMessages(items => [...items, { role: 'assistant', text: sourceHint + '几点和执行频率我记下了。要绑定哪个 Zepp Life 账号？' }]);
      }
      return;
    }
    if (draft && (/主账号|主号|第一个|备用|第二个|改成|改为|周末|工作日|每天/.test(value) || parseTime(value))) {
      const chosen = /备用|第二个/.test(value) ? enabled[1] : /主账号|主号|第一个/.test(value) ? enabled[0] : undefined;
      const time = parseTime(value);
      setDraft(current => current && ({ ...current, ...(chosen ? { accountId: chosen.id } : {}), ...(time ? { time } : {}), ...(/周末|工作日|每天/.test(value) ? { weekdays: parseDays(value) } : {}) }));
      setMessages(items => [...items, { role: 'assistant', text: sourceHint + '已更新草稿，请再检查一下任务卡。' }]);
      return;
    }
    setDraft(null);
    setMessages(items => [...items, { role: 'assistant', text: '这份设计稿目前演示刷步任务。试试“工作日早上 9 点给主账号刷步”，或从下面选择一个示例。' }]);
  }

  function reply(text: string) {
    const value = text.trim();
    if (!value || busy || aiThinking) return;
    setInput(''); setError('');
    setMessages(items => [...items, { role: 'user', text: value }]);
    setAiThinking(true);
    aiTimer.current = window.setTimeout(() => { setAiThinking(false); analyze(value); }, aiMode === 'model' ? 480 : 180);
  }

  async function create() {
    if (!draft?.accountId || !draft.time || !draft.weekdays.length) return;
    setBusy(true);
    try {
      const savedDraft = draft;
      await onCreate(savedDraft);
      setCreatedDraft(savedDraft);
      setDraft(null);
      setMessages(items => [...items, { role: 'assistant', text: '任务“' + savedDraft.name + '”已创建并启用，之后会按 ' + savedDraft.time + ' 的计划执行。' }]);
    } catch (cause) { setError(cause instanceof Error ? cause.message : String(cause)); }
    finally { setBusy(false); }
  }

  function setAccount(accountId: string) {
    setDraft(current => current && ({ ...current, accountId }));
    if (accountId) setMessages(items => [...items, { role: 'assistant', text: '账号已选好。检查一下草稿，确认后我会创建这个任务。' }]);
  }

  return <div className={embedded ? 'conversation-embed' : 'modal-overlay conversation-overlay'} onClick={embedded ? undefined : onClose}>
    <section className={'conversation-card' + (embedded ? ' conversation-card-embedded' : '')} role="dialog" aria-modal="true" aria-labelledby="conversation-title" onClick={event => event.stopPropagation()}>
      <header className="conversation-head"><div className="conversation-title"><MessageCircle size={18}/><div><h2 id="conversation-title">对话创建任务</h2><p>用一句话描述，我来整理成任务草稿</p></div></div><div className="conversation-head-actions"><button type="button" className={'ai-status ' + aiMode} aria-expanded={showAiInfo} onClick={() => setShowAiInfo(value => !value)}><Sparkles size={14}/>{aiMode === 'model' ? 'AI 解析已启用' : '本地规则'}<ChevronRight size={13}/></button><button type="button" className="icon-btn" aria-label="关闭" onClick={onClose}><X size={18}/></button></div></header>
      {showAiInfo && <div className="ai-info-panel"><div><strong>{aiMode === 'model' ? 'TimerBox AI' : '本地规则解析'}</strong><p>{aiMode === 'model' ? '只发送任务描述、可用任务类型和脱敏账号标签。密码、令牌和执行日志不会发送。' : '当前使用本机规则识别时间、星期和账号。模型恢复后可切回 AI 解析。'}</p></div><button type="button" className="btn btn-ghost btn-sm" onClick={() => { setAiMode(value => value === 'model' ? 'local' : 'model'); setShowAiInfo(false); }}>{aiMode === 'model' ? '切换本地规则' : '启用 AI 解析'}</button></div>}
      <div className="conversation-messages" aria-live="polite">
        {messages.map((message, index) => <div key={index} className={'conversation-message ' + message.role}><span className="conversation-avatar">{message.role === 'assistant' ? <Bot size={16}/> : <UserRound size={16}/>}</span><p>{message.text}</p></div>)}
        {aiThinking && <div className="conversation-thinking" role="status"><span className="ai-pulse"><Sparkles size={14}/></span><span>{aiMode === 'model' ? 'AI 正在理解这句话…' : '正在使用本地规则…'}</span><small>提取任务类型、时间和执行条件</small></div>}
        {messages.length === 1 && <div className="conversation-examples"><span>试试这样说</span>{['工作日早上 9 点给主账号刷步', '每天晚上 10 点给备用账号刷步', '每天 8:30 刷步'].map(example => <button key={example} type="button" onClick={() => reply(example)}>{example}<ChevronRight size={14}/></button>)}</div>}
        {draft && <div className="conversation-draft" aria-label="任务草稿">
          <div className="draft-topline"><span><Sparkles size={14}/>AI 生成的任务草稿</span><span className="draft-uncommitted">尚未保存</span></div>
          <label className="draft-field"><span>任务名称 <small>默认值</small></span><input value={draft.name} onChange={event => setDraft({ ...draft, name: event.target.value })}/></label>
          <label className="draft-field"><span>Zepp Life 账号 <small>{draft.accountId ? '来自描述' : '待确认'}</small></span><select value={draft.accountId} onChange={event => setAccount(event.target.value)}><option value="">选择账号</option>{enabled.map((account, index) => <option key={account.id} value={account.id}>{index === 0 ? '主账号' : '备用账号'} · {maskUser(account.user)}</option>)}</select></label>
          <div className="draft-field"><span>执行时间 <small>{draft.time ? '来自描述' : '待补充'}</small></span><div className="draft-time"><Clock3 size={15}/><input aria-label="执行时间" type="time" value={draft.time} onChange={event => setDraft({ ...draft, time: event.target.value })}/></div></div>
          <fieldset className="draft-days"><legend>重复</legend><div>{weekdayLabels.map((label, day) => <button key={day} type="button" aria-pressed={draft.weekdays.includes(day)} onClick={() => setDraft(current => current && ({ ...current, weekdays: current.weekdays.includes(day) ? current.weekdays.filter(value => value !== day) : [...current.weekdays, day].sort() }))}>{label}</button>)}</div></fieldset>
          <div className="draft-next"><span>本机执行 · 随机延后 0–10 分钟</span><strong>下次计划　{next ? next.day + ' ' + next.time : '请检查星期和时间'}</strong></div>
          <p className="draft-note">AI 只负责整理草稿。创建前请检查字段，确认后任务才会进入现有校验和调度流程。</p>
        </div>}
        {createdDraft && <div className="conversation-success" role="status"><div className="conversation-success-icon"><Check size={17}/></div><div><strong>任务已创建并启用</strong><p>{createdDraft.name} · {createdDraft.time} · {createdDraft.weekdays.length === 5 ? '工作日' : '按所选星期'}</p></div><button type="button" className="btn btn-ghost btn-sm" onClick={() => setCreatedDraft(null)}>继续创建</button></div>}
      </div>
      <div className="conversation-compose"><form onSubmit={event => { event.preventDefault(); reply(input); }}><input ref={inputRef} value={input} onChange={event => setInput(event.target.value)} placeholder="描述你想创建的任务…" aria-label="描述你想创建的任务"/><button className="btn btn-primary" type="submit" disabled={!input.trim()} aria-label="发送"><ArrowUp size={16}/></button></form><p>账号、时间和星期会在保存前供你核对</p></div>
      {error && <p className="conversation-error" role="alert">{error}</p>}
      {(draft || createdDraft) && <footer className="conversation-actions"><button type="button" className="btn btn-ghost" onClick={onClose}>返回 AI 管家</button>{draft && <button type="button" className="btn btn-ghost" onClick={() => inputRef.current?.focus()}>继续对话修改</button>}{draft && <button type="button" className="btn btn-primary" disabled={busy || !draft.accountId || !draft.weekdays.length || !draft.time} onClick={() => void create()}>{busy ? '正在创建…' : <><Check size={15}/>确认并启用</>}</button>}</footer>}
    </section>
  </div>;
}
