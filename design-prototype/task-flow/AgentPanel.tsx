import { useEffect, useRef, useState } from 'react';
import { ArrowUp, ChevronRight, CircleAlert, Clock3, ListChecks, RotateCcw, Sparkles, X } from 'lucide-react';
import type { Account, TaskConfig } from '../../src/api';
import ConversationCreate, { type Draft } from './ConversationCreate';
import petAvatar from './pet-assets/avatar.png?inline';

type AgentPanelProps = {
  tasks: TaskConfig[];
  accounts: Account[];
  onClose: () => void;
  onOpenTask: (id: string) => void;
  onCreate: (draft: Draft) => Promise<void>;
  onNotify: (text: string, tone?: 'info' | 'error') => void;
};

type Scene = 'welcome' | 'schedule' | 'plan' | 'recovery' | 'create';

function PetAvatar() {
  return <img className="pet-avatar-art" src={petAvatar} alt="" aria-hidden="true"/>;
}

function taskKindLabel(task: TaskConfig) {
  if (task.kind === 'zepp-step') return '刷步';
  if (task.kind === 'daily-checkin') return '签到';
  if (task.kind === 'site-checkin') return '站点签到';
  return '手动核验';
}

export default function AgentPanel({ tasks, accounts, onClose, onOpenTask, onCreate, onNotify }: AgentPanelProps) {
  const [scene, setScene] = useState<Scene>('welcome');
  const [input, setInput] = useState('');
  const [activeQuery, setActiveQuery] = useState('');
  const inputRef = useRef<HTMLInputElement>(null);

  const enabledTasks = tasks.filter(task => task.enabled);
  const accountCount = accounts.filter(account => account.enabled).length;

  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  function ask(question: string, next: Exclude<Scene, 'welcome' | 'create'>) {
    setActiveQuery(question);
    setScene(next);
  }

  function send() {
    const value = input.trim();
    if (!value) return;
    setInput('');
    if (/创建|新建|刷步/.test(value)) ask(value, 'plan');
    else if (/失败|错误|日志|异常/.test(value)) ask(value, 'recovery');
    else ask(value, 'schedule');
  }

  return <div className="agent-overlay" onClick={onClose}>
    <aside className="agent-panel" role="dialog" aria-modal="true" aria-labelledby="agent-title" onClick={event => event.stopPropagation()}>
      <header className="agent-head">
        <div className="agent-heading">
          <span className="agent-mark"><PetAvatar/></span>
          <div>
            <div className="agent-title-line"><h2 id="agent-title">盒仔玥玥</h2><span className="agent-live"><i/>醒着呢</span></div>
            <p>TimerBox 的电子伙伴</p>
          </div>
        </div>
        <button type="button" className="icon-btn" aria-label="关闭盒仔玥玥" onClick={onClose}><X size={18}/></button>
      </header>

      <div className="agent-context">
        <span className="agent-context-icon"><ListChecks size={14}/></span>
        <div><strong>当前查看：任务计划</strong><span>{tasks.length} 项任务 · {accountCount} 个启用账号 · 本机工作区</span></div>
        <button type="button" className="agent-context-change" onClick={() => onNotify('设计稿中会根据当前页面自动切换上下文')}>自动</button>
      </div>

      <div className="agent-body" aria-live="polite">
        {scene === 'create' ? <ConversationCreate embedded accounts={accounts} onClose={() => setScene('welcome')} onCreate={async draft => { await onCreate(draft); }} /> : <>
        {scene === 'welcome' && <>
          <div className="agent-welcome">
            <div className="agent-welcome-intro"><span className="agent-welcome-avatar"><PetAvatar/></span><div><span className="agent-welcome-kicker">你的 TimerBox 小助手</span><h3>嗨，今天想先处理什么？</h3><p>查任务、看记录，或者直接告诉我想创建的计划。</p></div></div>
            <div className="agent-workspace-glance"><span><i/>已连接当前工作区</span><span>{enabledTasks.length} 项启用任务 · {accountCount} 个账号</span></div>
            <div className="agent-prompts"><span>可以从这里开始</span><button type="button" onClick={() => ask('看看今天的执行安排', 'schedule')}><span><strong>查看今天的安排</strong><small>任务和下一次执行时间</small></span><ChevronRight size={15}/></button><button type="button" onClick={() => ask('解释最近的失败记录', 'recovery')}><span><strong>检查运行记录</strong><small>一起看看异常和失败原因</small></span><ChevronRight size={15}/></button><button type="button" onClick={() => ask('帮我创建一个刷步任务', 'plan')}><span><strong>创建一个新任务</strong><small>玥玥会陪你一步步补全</small></span><ChevronRight size={15}/></button></div>
            <p className="agent-welcome-note"><Sparkles size={13}/>涉及保存或执行时先给你确认 · 密码、令牌和完整日志不会发送</p>
          </div>
        </>}

        {scene === 'schedule' && <>
          <div className="agent-message agent-message-user"><div className="agent-bubble"><p>{activeQuery}</p></div></div>
          <div className="agent-message agent-message-assistant"><span className="agent-avatar"><PetAvatar/></span><div className="agent-bubble"><p>今天有 {enabledTasks.length} 项启用任务。我按下一次执行时间列出来了。</p></div></div>
          <div className="agent-result-card"><div className="agent-card-label"><span><Clock3 size={14}/>今天的执行安排</span><span className="agent-card-time">本机时间</span></div>{enabledTasks.slice(0, 4).map((task, index) => <button type="button" className="agent-task-row" key={task.id} onClick={() => onOpenTask(task.id)}><span className="agent-task-time">{index === 0 ? '08:30' : task.schedule.times[0] || '待定'}</span><span><strong>{task.name}</strong><small>{taskKindLabel(task)} · {task.cloud ? '云端执行' : '本机执行'}</small></span><ChevronRight size={14}/></button>)}<div className="agent-card-footer"><button type="button" className="agent-text-button" onClick={() => onNotify('已定位到任务计划')}>打开完整计划</button></div></div>
        </>}

        {scene === 'plan' && <>
          <div className="agent-message agent-message-user"><div className="agent-bubble"><p>{activeQuery}</p></div></div>
          <div className="agent-message agent-message-assistant"><span className="agent-avatar"><PetAvatar/></span><div className="agent-bubble"><p>我会在这里陪你补齐账号、时间和星期，整理好后先给你检查，再由你确认保存。</p></div></div>
          <div className="agent-action-card"><div className="agent-card-label"><span><Sparkles size={14}/>下一步</span><span className="agent-risk low">低风险</span></div><strong>在这里创建刷步任务</strong><p>我会陪你补齐账号、时间和星期，生成预览后再保存。确认前不会创建任务。</p><div className="agent-plan-preview"><span>将要新增</span><strong>1 项本机定时任务</strong><small>接下来补充账号、执行时间和重复周期</small></div><button type="button" className="btn btn-primary btn-sm" onClick={() => setScene('create')}><Sparkles size={14}/>开始描述任务</button></div>
        </>}

        {scene === 'recovery' && <>
          <div className="agent-message agent-message-user"><div className="agent-bubble"><p>{activeQuery}</p></div></div>
          <div className="agent-message agent-message-assistant"><span className="agent-avatar"><PetAvatar/></span><div className="agent-bubble"><p>我看了当前可见的运行记录。现在没有失败日志，不过有一项授权状态可以检查一下。</p></div></div>
          <div className="agent-warning-card"><div className="agent-card-label"><span><CircleAlert size={14}/>需要关注</span><span className="agent-risk medium">建议检查</span></div><strong>AgentRouter · 每日核验</strong><p>当前任务可以继续保留。下一步可以打开任务详情，检查授权是否仍然有效。</p><div className="agent-inline-actions"><button type="button" className="agent-text-button" onClick={() => onOpenTask(tasks.find(task => task.kind === 'daily-checkin')?.id || tasks[0]?.id || '')}>查看任务</button><button type="button" className="btn btn-ghost btn-sm" onClick={() => onNotify('已加入待处理事项')}>稍后处理</button></div></div>
        </>}

        </>}
      </div>

      {scene !== 'create' && <div className="agent-compose"><form onSubmit={event => { event.preventDefault(); send(); }}><input ref={inputRef} value={input} onChange={event => setInput(event.target.value)} placeholder="和盒仔玥玥说说，你想查什么或做什么" aria-label="向盒仔玥玥提问"/><button className="btn btn-primary" type="submit" disabled={!input.trim()} aria-label="发送消息"><ArrowUp size={16}/></button></form><div className="agent-compose-meta"><span><Sparkles size={12}/>只通过已授权的应用能力操作</span><button type="button" onClick={() => onNotify('模型设置将在设置页开放')}>模型设置</button></div></div>}

      {scene === 'recovery' && <div className="agent-recovery-strip"><RotateCcw size={14}/><span>结果不确定时，我会先重新读取状态，避免重复执行。</span></div>}
    </aside>
  </div>;
}
