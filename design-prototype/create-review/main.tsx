import { createRoot } from 'react-dom/client';
import { useState, useRef } from 'react';
import '../../src/tokens.css';
import '../../src/App.css';
import '../../src/styles/shell.css';
import '../../src/styles/workspace.css';
import TaskCreateModal from '../../src/App/views/TaskCreateModal';
import type { NewCheckin } from '../../src/App/meta';
import Proposal from './Proposal';
import { ArrowUpRight, CircleCheck, Plus } from 'lucide-react';
import './review.css';
import type { SiteTemplate } from '../../src/api';

const accounts = ['13800001234', '13900005678'].map((user, id) => ({
  user,
  id: String(id),
  enabled: true,
  password: '',
}));
const templates: SiteTemplate[] = [
  {
    id: 'agentrouter.daily-login',
    label: 'AgentRouter',
    version: 1,
    origin: 'https://agentrouter.org',
    action: { Relogin: {} },
    methods: [{ id: 'github', label: 'GitHub', verified: false }],
  },
];
const current = new URLSearchParams(location.search).has('current');
function Review() {
  const [open, setOpen] = useState(true);
  const [checkin, setCheckin] = useState<NewCheckin | null>(null);
  const form = useRef<HTMLFormElement>(null);
  const [note, setNote] = useState('');
  const close = () => {
    setOpen(false);
    setCheckin(null);
    setNote('');
  };
  function finish(message: string) {
    close();
    setNote(message);
  }
  return (
    <>
      <nav className="review-bar">
        <span>
          <b>TimerBox</b>　/　{current ? '当前界面' : '改版提案'}　·　演示数据
        </span>
        <a href={current ? '?' : '?current'} target="_blank" rel="noopener">
          {current ? '查看提案' : '对比现状'} <ArrowUpRight size={15} />
        </a>
      </nav>
      {!open ? (
        <main className="review-end">
          {note && <CircleCheck size={36} />}
          <h2>{note || '新建任务'}</h2>
          <p>离线演示，不会登录、保存或执行任务。</p>
          <button
            className="btn btn-primary"
            onClick={() => {
              setNote('');
              setOpen(true);
            }}
          >
            <Plus size={16} />
            新建任务
          </button>
        </main>
      ) : current ? (
        <TaskCreateModal
          accounts={accounts}
          tasks={[]}
          templates={templates}
          onTemplates={() => {}}
          newCheckin={checkin}
          onNewCheckin={setCheckin}
          onAddTask={async () => {
            finish('已模拟提交');
            return undefined;
          }}
          onReload={async () => {}}
          onCreateCheckin={async () => finish('已模拟绑定')}
          onClose={close}
          onNotify={setNote}
          checkinForm={form}
        />
      ) : (
        <Proposal accounts={accounts} templates={templates} close={close} finish={finish} />
      )}
      {open && note && (
        <div role="status" className="review-toast" onClick={() => setNote('')}>
          {note}
        </div>
      )}
    </>
  );
}
createRoot(document.getElementById('root')!).render(<Review />);
