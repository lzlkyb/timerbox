import { useRef, useState } from 'react';
import {
  Bell,
  CalendarCheck,
  ChevronDown,
  ChevronRight,
  CircleHelp,
  Footprints,
  KeyRound,
  Monitor,
  Pencil,
  Plus,
  SlidersHorizontal,
  X,
  ChartNoAxesColumnIncreasing,
  CircleAlert,
  Check,
  Settings2,
} from 'lucide-react';
import { KIND_LABEL, maskUser, type Account, type SiteTemplate, type TaskKind } from '../../src/api';
import { useModalFocus } from '../../src/useModalFocus';
import BaseDialog from '../../src/BaseDialog';
import { ZeppSteps, type ZeppChecks } from '../../src/ZeppSteps';
import ZeppFields from '../../src/TaskCard/ZeppFields';
import { defaultStepSettings, formatRange, stepModeLabel, type StepSettings } from '../../src/zeppPlan';
import { STEP_PRESETS, matchPreset, stepErrors, staggerTimes } from '../../src/zeppPresets';
import { TimeEditor } from '../../src/TimePicker';
import { parseTimes } from '../../src/timeEditor';
import RandomDelay from '../../src/RandomDelay';
import WeekdayPicker from '../../src/WeekdayPicker';
import NumberField from '../../src/NumberField';
import CheckinForm from '../../src/App/views/CheckinForm';
import type { NewCheckin } from '../../src/App/meta';
import SiteLogo from '../../src/brand/SiteLogo';
import { siteBrand } from '../../src/brand/sites';
import candidates from '../../src-tauri/assets/sites/签到候选.json';
import Preview from './Preview';

const icons = {
  'zepp-step': Footprints,
  'site-checkin': KeyRound,
  'daily-checkin': CalendarCheck,
  'manual-checkin': Bell,
};
const platforms = {
  workbuddy: 'WorkBuddy',
  'workbuddy-ai': 'WorkBuddy 国际版',
  xingchi: '星驰 API',
  minimax: 'MiniMax Code',
  modelscope: '魔搭 ModelScope',
  'agentrouter-claim': 'AgentRouter · 自动领取',
  agentrouter: 'AgentRouter · 只核验到账',
};
function defaults(kind: TaskKind) {
  return {
    name: '',
    text: kind === 'zepp-step' ? '08:30 12:39 22:49' : '09:00',
    weekdays: [0, 1, 2, 3, 4, 5, 6],
    jitter: kind === 'site-checkin' || kind === 'zepp-step' ? 10 : 0,
  };
}
function target(s: StepSettings) {
  if (s.step_mode === 'range') return formatRange(s.min_step, s.max_step);
  if (s.step_mode === 'fixed') return formatRange(s.fixed_step, s.fixed_step);
  if (s.step_mode === 'segments') return s.segments.length + ' 个时段';
  return s.daily_goal ? '目标 ' + s.daily_goal + ' 步' : '+' + formatRange(s.inc_min, s.inc_max);
}

type Props = {
  accounts: Account[];
  templates: SiteTemplate[];
  close: () => void;
  finish: (message: string) => void;
};
export default function Proposal({ accounts, templates, close, finish }: Props) {
  const [kind, setKind] = useState<TaskKind>('zepp-step');
  const [drafts, setDrafts] = useState<Partial<Record<TaskKind, ReturnType<typeof defaults>>>>({});
  const draft = drafts[kind] ?? defaults(kind);
  const edit = (change: Partial<typeof draft>) => setDrafts({ ...drafts, [kind]: { ...draft, ...change } });
  const [picked, setPicked] = useState<string[]>(accounts.length === 1 ? [accounts[0].id] : []);
  const [checks, setChecks] = useState<ZeppChecks>([false, false]);
  const [step, setStep] = useState(defaultStepSettings);
  const [platform, setPlatform] = useState<keyof typeof platforms>('workbuddy');
  const [manual, setManual] = useState(candidates[0]);
  const [checkin, setCheckin] = useState<NewCheckin>({
    template: templates[0].id,
    method: templates[0].methods[0].id,
  });
  const [alias, setAlias] = useState('');
  const [guide, setGuide] = useState(false);
  const [custom, setCustom] = useState(false);
  const [editing, setEditing] = useState(false);
  const [more, setMore] = useState(false);
  const [leave, setLeave] = useState(false);
  const card = useRef<HTMLDivElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const zepp = kind === 'zepp-step';
  const daily = kind === 'daily-checkin';
  const site = kind === 'site-checkin';
  const browser = daily && !platform.startsWith('agentrouter') && platform !== 'modelscope';
  const { times, error } = parseTimes(draft.text);
  const schedule = { times, weekdays: draft.weekdays, jitter_mins: draft.jitter };
  const issue = zepp ? stepErrors(step)[0] : undefined;
  const problem =
    (error ? '请检查执行时间格式' : '') ||
    (!times.length ? '请填写执行时间' : issue || (zepp && !picked.length ? '请至少选择一个执行账号' : ''));
  const presetId = matchPreset(step);
  const preset = STEP_PRESETS.find((p) => p.id === presetId);
  const action = zepp
    ? picked.length > 1
      ? '创建 ' + picked.length + ' 条任务'
      : '创建任务'
    : site
      ? '绑定账号并创建'
      : daily
        ? browser
          ? '登录 ' + platforms[platform].replace(' 国际版', '').replace(' API', '')
          : '验证并创建任务'
        : '创建提醒';
  const detail = zepp
    ? step.step_mode === 'range' && step.ramp_floor_pct < 100
      ? step.ramp_end + ' 前按执行时刻折算步数。'
      : step.step_mode === 'incremental'
        ? '按已有 0 步估算，实际以执行时的步数为准。'
        : stepModeLabel(step.step_mode) + ' · ' + target(step)
    : site
      ? '绑定账号后，本机按计划签到。'
      : daily
        ? platform === 'agentrouter'
          ? '只核验到账，不领取。'
          : '授权成功后，按计划在本机自动签到。'
        : '提醒你自行签到，完成后手动确认。';
  function dismiss() {
    const changed = Object.entries(drafts).some(
      ([key, value]) => JSON.stringify(value) !== JSON.stringify(defaults(key as TaskKind)),
    );
    if (
      kind !== 'zepp-step' ||
      changed ||
      picked.length ||
      alias ||
      platform !== 'workbuddy' ||
      manual !== candidates[0] ||
      JSON.stringify(step) !== JSON.stringify(defaultStepSettings())
    )
      setLeave(true);
    else close();
  }
  useModalFocus(card, dismiss, false, !leave);
  function reveal(button: HTMLElement) {
    requestAnimationFrame(() => button.scrollIntoView({ block: 'start' }));
  }
  // 复用现有逐个添加面板，展开后把整个编辑区带入视野。
  function addTime() {
    setEditing(true);
    requestAnimationFrame(() => {
      const editor = scroller.current?.querySelector<HTMLElement>('.time-editor');
      editor?.querySelector<HTMLButtonElement>('.time-input-row button')?.click();
      requestAnimationFrame(() => {
        editor?.querySelector<HTMLInputElement>('.time-part')?.focus({ preventScroll: true });
        editor?.closest('section')?.scrollIntoView({ block: 'start' });
      });
    });
  }
  return (
    <div className="modal-overlay review-overlay" onClick={dismiss}>
      <div
        className="modal-card proposal"
        ref={card}
        role="dialog"
        aria-modal="true"
        aria-labelledby="heading"
        tabIndex={-1}
        onClick={(e) => e.stopPropagation()}
      >
        <header className="modal-head">
          <h2 id="heading">新建任务</h2>
          <span className="create-local" title="新任务默认在本机执行，支持云端的任务可在创建后切换。">
            <Monitor size={16} />
            本地执行
          </span>
          <button className="icon-btn" onClick={dismiss} aria-label="关闭">
            <X size={20} />
          </button>
        </header>
        <div className="kinds" role="group" aria-label="任务类型">
          {(Object.keys(KIND_LABEL) as TaskKind[]).map((key) => {
            const Icon = icons[key];
            return (
              <button
                key={key}
                aria-pressed={kind === key}
                onClick={() => {
                  if (kind === key) return;
                  setKind(key);
                  setEditing(false);
                  setMore(false);
                  setGuide(false);
                  setCustom(false);
                  scroller.current!.scrollTop = 0;
                }}
              >
                <Icon size={18} />
                {KIND_LABEL[key]}
              </button>
            );
          })}
        </div>
        <form
          className="create-form"
          onSubmit={(e) => {
            e.preventDefault();
            if (!problem)
              finish(
                (daily || site ? '演示到此结束，正式版将进行授权' : '已模拟' + action) +
                  (draft.name.trim() ? ' · ' + draft.name.trim() : ''),
              );
          }}
        >
          <div className="layout">
            <div className="modal-body" ref={scroller}>
              {zepp && (
                <>
                  <section>
                    <div className="line">
                      <h3>
                        执行账号 <small>可多选</small>
                      </h3>
                      <button
                        type="button"
                        className="minor"
                        aria-expanded={guide}
                        onClick={() => setGuide(!guide)}
                      >
                        <CircleHelp />
                        刷步前准备
                      </button>
                    </div>
                    <div className="account-picks" role="group" aria-label="执行账号">
                      {accounts.map((a) => (
                        <label key={a.id} className="account-pick">
                          <input
                            type="checkbox"
                            checked={picked.includes(a.id)}
                            onChange={(e) =>
                              setPicked(e.target.checked ? [...picked, a.id] : picked.filter((v) => v !== a.id))
                            }
                          />
                          {maskUser(a.user)}
                        </label>
                      ))}
                    </div>
                    {guide && <ZeppSteps compact checks={checks} onCheck={setChecks} />}
                  </section>
                  <section>
                    <div className="line">
                      <h3>步数目标</h3>
                      <button
                        type="button"
                        className="minor"
                        aria-expanded={custom}
                        onClick={(e) => {
                          setCustom(!custom);
                          if (!custom) reveal(e.currentTarget);
                        }}
                      >
                        <SlidersHorizontal />
                        {custom ? '收起参数' : '自定义'}
                      </button>
                    </div>
                    <label className="target">
                      <ChartNoAxesColumnIncreasing size={20} />
                      <b>{preset?.label || stepModeLabel(step.step_mode)}</b>
                      <span>{target(step)}</span>
                      <ChevronDown size={16} />
                      <select
                        aria-label="步数预设"
                        value={preset?.id ?? 'custom'}
                        onChange={(e) => {
                          const choice = STEP_PRESETS.find((p) => p.id === e.target.value);
                          setStep(choice ? { ...step, ...choice.patch } : defaultStepSettings());
                        }}
                      >
                        {!preset && (
                          <option value="custom" disabled>
                            {stepModeLabel(step.step_mode)} · {target(step)}
                          </option>
                        )}
                        <option value="default">恢复默认步数设置</option>
                        {STEP_PRESETS.map((p) => (
                          <option key={p.id} value={p.id}>
                            {p.label} · {p.desc}
                          </option>
                        ))}
                      </select>
                    </label>
                    {custom && (
                      <ZeppFields
                        spec={{ ...step, kind: 'zepp-step', account_id: '' }}
                        schedule={schedule}
                        onChange={(patch) => setStep({ ...step, ...(patch as Partial<StepSettings>) })}
                        onCommit={() => {}}
                        onChangeSchedule={(p) => edit({ jitter: p.jitter_mins ?? draft.jitter })}
                      />
                    )}
                  </section>
                </>
              )}
              {site && (
                <CheckinForm
                  templates={templates}
                  value={checkin}
                  onChange={setCheckin}
                  onTemplates={() => {}}
                  hint={() => null}
                  notify={() => {}}
                />
              )}
              {daily && (
                <section>
                  <h3>签到平台</h3>
                  <div className="platform">
                    <SiteLogo brand={siteBrand(platform)!} />
                    <select
                      aria-label="签到平台"
                      value={platform}
                      onChange={(e) => setPlatform(e.target.value as keyof typeof platforms)}
                    >
                      {Object.entries(platforms).map(([id, name]) => (
                        <option key={id} value={id}>
                          {name}
                        </option>
                      ))}
                    </select>
                  </div>
                  <p className="hint">
                    {browser
                      ? '登录 ' + platforms[platform] + ' 后自动保存账号并创建任务。'
                      : platform === 'modelscope'
                        ? '正式版需填写账号昵称和魔搭访问令牌。'
                        : '正式版需填写账号昵称、站点账号和密码，可选择换长期令牌或保存密码。'}
                    演示稿不接收凭据。
                  </p>
                </section>
              )}
              {kind === 'manual-checkin' && (
                <section>
                  <h3>提醒目标</h3>
                  <div className="platform">
                    {siteBrand(manual.id) && <SiteLogo brand={siteBrand(manual.id)!} />}
                    <select
                      aria-label="提醒目标"
                      value={manual.id}
                      onChange={(e) => setManual(candidates.find((c) => c.id === e.target.value)!)}
                    >
                      {candidates.map((c) => (
                        <option key={c.id} value={c.id}>
                          {c.label}
                        </option>
                      ))}
                    </select>
                  </div>
                  <p className="hint">
                    {manual.origin} · {manual.note}
                  </p>
                </section>
              )}
              <section
                onBlurCapture={(event) => {
                  // 小时满两位时会同步跳到分钟，旧的失焦补零逻辑会把新值改回去。两位数字无需补零。
                  const input = event.target;
                  if (input instanceof HTMLInputElement && input.matches('.time-part') && input.value.length === 2) {
                    event.stopPropagation();
                  }
                }}
              >
                <div className="line">
                  <h3>执行时间</h3>
                  <button
                    type="button"
                    className="minor"
                    disabled={!times.length}
                    aria-expanded={editing || !times.length}
                    onClick={(e) => {
                      setEditing(!editing);
                      if (!editing) reveal(e.currentTarget);
                    }}
                  >
                    {editing || !times.length ? (
                      <>
                        <Check />
                        完成编辑
                      </>
                    ) : (
                      <>
                        <Pencil />
                        批量编辑
                      </>
                    )}
                  </button>
                </div>
                {editing || !times.length ? (
                  <TimeEditor
                    required
                    value={draft.text}
                    onInput={(text) => edit({ text })}
                    onChange={(v) => edit({ text: v.join(' ') })}
                  />
                ) : (
                  <div className="slots">
                    {times.map((t) => (
                      <span key={t}>
                        {t}
                        <button
                          type="button"
                          aria-label={'删除 ' + t}
                          onClick={() => {
                            if (times.length === 1) setEditing(true);
                            edit({ text: times.filter((v) => v !== t).join(' ') });
                          }}
                        >
                          <X size={14} />
                        </button>
                      </span>
                    ))}
                    <button type="button" className="add-slot" onClick={addTime}>
                      <Plus size={15} />
                      添加
                    </button>
                  </div>
                )}
              </section>
              <section className="extras">
                <button
                  type="button"
                  className="expand"
                  aria-expanded={more}
                  onClick={(e) => {
                    setMore(!more);
                    if (!more) reveal(e.currentTarget);
                  }}
                >
                  <Settings2 size={17} />
                  更多设置{' '}
                  <small>
                    {draft.name || '任务名称'}、重复星期、随机延迟{picked.length > 1 && zepp ? '、错峰' : ''}
                  </small>
                  {more ? <ChevronDown /> : <ChevronRight />}
                </button>
                {more && (
                  <div className="create-rules">
                    {daily && (
                      <label className="field">
                        <span>账号昵称</span>
                        <input
                          value={alias}
                          onChange={(e) => setAlias(e.target.value)}
                          maxLength={24}
                          placeholder="默认跟随账号"
                        />
                      </label>
                    )}
                    <label className="field">
                      <span>任务名称</span>
                      <input
                        value={draft.name}
                        onChange={(e) => edit({ name: e.target.value })}
                        maxLength={100}
                        placeholder="留空自动命名"
                      />
                    </label>
                    <div className="field">
                      <span>重复星期</span>
                      <WeekdayPicker value={draft.weekdays} onChange={(weekdays) => edit({ weekdays })} />
                    </div>
                    <div className="field">
                      <span>随机延迟</span>
                      <RandomDelay value={draft.jitter} onChange={(jitter) => edit({ jitter })} />
                    </div>
                    {zepp && picked.length > 1 && (
                      <div className="field">
                        <span>多账号错峰</span>
                        <NumberField
                          label="多账号错峰分钟数"
                          unit="分钟"
                          min={0}
                          max={15}
                          value={step.stagger_mins}
                          onChange={(stagger_mins) => setStep({ ...step, stagger_mins })}
                        />
                        <p className="hint">
                          第 2 个账号 · {staggerTimes(times, 1, step.stagger_mins).join(' / ')}
                        </p>
                      </div>
                    )}
                  </div>
                )}
              </section>
            </div>
            <Preview
              schedule={schedule}
              step={zepp ? step : undefined}
              count={picked.length}
              detail={detail}
              error={issue}
            />
          </div>
          <footer className="create-actions">
            <span role="status" className={problem ? 'blocked' : ''}>
              {problem ? (
                <>
                  <CircleAlert size={16} />
                  {problem}
                </>
              ) : zepp ? (
                '将创建 ' +
                picked.length +
                ' 条任务，' +
                (draft.weekdays.length === 7 ? '每天' : '每个执行日') +
                '共执行 ' +
                picked.length * times.length +
                ' 次'
              ) : daily || site ? (
                '演示模式，不会发起真实授权'
              ) : (
                '仅提醒，不会自动领取'
              )}
            </span>
            <button type="button" className="cancel" onClick={dismiss}>
              取消
            </button>
            <button type="submit" className="btn btn-primary" disabled={!!problem}>
              {action}
            </button>
          </footer>
        </form>
        {leave && (
          <BaseDialog
            className="task-unsaved-dialog"
            aria-label="尚有未保存的新任务"
            onDismiss={() => setLeave(false)}
          >
            <h2>尚有未保存的新任务</h2>
            <p>关闭后，已填写的内容将被清除。</p>
            <div className="modal-actions">
              <button className="btn btn-ghost" onClick={close}>
                放弃创建
              </button>
              <button className="btn btn-primary" onClick={() => setLeave(false)}>
                继续编辑
              </button>
            </div>
          </BaseDialog>
        )}
      </div>
    </div>
  );
}
