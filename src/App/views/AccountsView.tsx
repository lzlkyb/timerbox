import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import "./secondary.css";
import { Check, CircleAlert, ShieldCheck, Info, Plus, Trash2, UsersRound, Search, Gift, Cloud, Monitor, ChevronDown } from "lucide-react";
import { api, maskUser, type Account, type BindProgress, type DailySite, type RunRecord, type SiteCheckinTask, type SiteConnection, type SiteTemplate, type TaskConfig } from "../../api";
import AccountAddModal from "./AccountAddModal";
import SiteLogo from "../../brand/SiteLogo";
import { siteBrand } from "../../brand/sites";
import { ZeppSteps } from "../../ZeppSteps";
import { ActivityBars } from "./Footprints";
import { activity } from "../../activity";
import { accountUsage } from "../../accountUsage";
import { creditText } from "../../执行明细";
import { useLocalDay } from "../../useNow";
import AccountAssets, { accountBalance } from "./AccountAssets";
import PasswordField from "../../PasswordField";

interface Props {
  active: boolean;
  accounts: Account[];
  tasks?: TaskConfig[];
  logs?: RunRecord[];
  dailyBindings?: Record<string, string>;
  onViewLog?: (id: string) => void;
  connections?: SiteConnection[];
  templates?: SiteTemplate[];
  binding?: BindProgress | null;
  onCancelBind?: () => void;
  onBind?: (task: SiteCheckinTask, mode: "reauth") => void;
  onCreateTaskFor?: (connection: SiteConnection) => void;
  onRemoveConnection?: (connection: SiteConnection) => void;
  confirmRemoveConnection?: string | null;
  /** 从玥玥结果卡进入时，定位并启动指定连接的重新授权。 */
  focusConnectionId?: string | null;
  onViewTask?: (taskId: string) => void;
  showAdd: boolean;
  onOpenAdd: () => void;
  onAddDaily: (site: DailySite, targetId?: string) => void;
  onAddWebsite: () => void;
  onCloseAdd: () => void;
  draftUser: string;
  draftPassword: string;
  onDraftUser: (value: string) => void;
  onDraftPassword: (value: string) => void;
  onAdd: () => Promise<void> | void;
  onSavePassword: (user: string, password?: string) => Promise<boolean | void> | boolean | void;
  onToggle: (user: string, enabled: boolean) => void;
  onRemove: (user: string) => void;
  /** 移除已进入待确认态的账号：按钮要显式变成「确认移除」 */
  confirmRemove: string | null;
}

function isWorkbuddy(site: DailySite) {
  return site === "workbuddy" || site === "workbuddy-ai";
}

// 与搜索、筛选无关，先查询整页的授权，再决定哪些行需要提示。旧版令牌没有有效期。
function useExpiry(active: boolean, tasks: TaskConfig[] | undefined, day: string) {
  const [expiry, setExpiry] = useState(new Map<string, number | null>());
  useEffect(() => {
    if (!active) return;
    let alive = true;
    const ids = (tasks ?? []).filter(t => t.kind === "daily-checkin" && isWorkbuddy(t.site)).map(t => t.id);
    void Promise.all(ids.map(async id => [id, await api.workbuddyLoginState(id).catch(() => null)] as const))
      .then(rows => { if (alive) setExpiry(new Map(rows)); });
    return () => { alive = false; };
  }, [active, tasks, day]);
  return expiry;
}

function DailyRow({ children, records, day }: { children: ReactNode; records?: RunRecord[]; day: string }) {
  const [open, setOpen] = useState(false);
  const row = useRef<HTMLDetailsElement>(null);
  const days = useMemo(() => open && records ? activity(records, day, 7).days : null, [open, records, day]);
  useEffect(() => {
    if (open) row.current?.scrollIntoView?.({ block: "nearest" });
  }, [open]);
  return <details ref={row} onToggle={event => setOpen(event.currentTarget.open)}>
    {children}
    {days && <div className="account-trend"><small>近 7 天执行次数</small><ActivityBars days={days} /></div>}
  </details>;
}

/** 账号：密码单向下行（读回来的永远是空串，输入新值才提交） */
export default function AccountsView({
  active,
  accounts, tasks, logs = [], dailyBindings = {}, onViewLog, connections = [], templates = [], binding, onCancelBind,
  onBind, onCreateTaskFor, onRemoveConnection, confirmRemoveConnection, focusConnectionId, onViewTask,
  showAdd,
  onOpenAdd,
  onAddDaily,
  onAddWebsite,
  onCloseAdd,
  draftUser,
  draftPassword,
  onDraftUser,
  onDraftPassword,
  onAdd,
  onSavePassword,
  onToggle,
  onRemove,
  confirmRemove,
}: Props) {
  const [issuesOnly, setIssuesOnly] = useState(false);
  const [query, setQuery] = useState("");
  const [passwordEdit, setPasswordEdit] = useState<string | null>(null);
  const [passwordDraft, setPasswordDraft] = useState("");
  const [passwordVisible, setPasswordVisible] = useState(false);
  const [passwordSaved, setPasswordSaved] = useState<string | null>(null);
  const [passwordBusy, setPasswordBusy] = useState(false);
  const reauthStarted = useRef<string | null>(null);
  useEffect(() => {
    if (!passwordSaved) return;
    const timer = window.setTimeout(() => setPasswordSaved(null), 2400);
    return () => window.clearTimeout(timer);
  }, [passwordSaved]);
  function startPasswordEdit(user: string) {
    setPasswordEdit(user);
    setPasswordDraft("");
    setPasswordVisible(false);
    setPasswordSaved(null);
  }
  function cancelPasswordEdit() {
    setPasswordEdit(null);
    setPasswordDraft("");
    setPasswordVisible(false);
  }
  async function savePassword(user: string) {
    const value = passwordDraft;
    if (!value || passwordBusy) return;
    setPasswordBusy(true);
    try {
      const ok = await onSavePassword(user, value);
      if (ok === false) return;
      setPasswordEdit(null);
      setPasswordDraft("");
      setPasswordVisible(false);
      setPasswordSaved(user);
    } finally {
      setPasswordBusy(false);
    }
  }
  const term = query.trim().toLowerCase();
  const matches = (...values: string[]) => values.some(value => value.toLowerCase().includes(term));
  const daily = tasks?.filter(t => t.kind === "daily-checkin") ?? [];
  const dailySite: Record<DailySite, string> = { workbuddy: "WorkBuddy", "workbuddy-ai": "WorkBuddy 国际版", xingchi: "星驰 API", minimax: "MiniMax Code", modelscope: "魔搭 ModelScope", agentrouter: "AgentRouter", "agentrouter-claim": "AgentRouter" };
  const zepp = tasks?.filter(t => t.kind === "zepp-step");
  // 脱敏标签可能相同，只按授权 ID 合并同一个站点账号的任务。
  const sites = connections.map(connection => {
    const linked = tasks?.filter((t): t is SiteCheckinTask => t.kind === "site-checkin" && t.connection === connection.id) ?? [];
    const expired = connection.auth_state !== "ok" || linked.some(t => connection.paused_tasks.includes(t.id));
    return { connection, linked, expired };
  }).sort((a, b) => Number(b.expired) - Number(a.expired));
  useEffect(() => {
    if (!active || !focusConnectionId || reauthStarted.current === focusConnectionId) return;
    const site = sites.find(item => item.connection.id === focusConnectionId);
    if (!site) return;
    Array.from(document.querySelectorAll<HTMLElement>("[data-connection-id]"))
      .find(element => element.dataset.connectionId === focusConnectionId)
      ?.scrollIntoView({ block: "center" });
    const task = site.linked[0];
    if (!task || !onBind) return;
    reauthStarted.current = focusConnectionId;
    onBind(task, "reauth");
  }, [active, focusConnectionId, onBind, sites]);
  const expiredSites = sites.filter(site => site.expired);
  const day = useLocalDay();
  const expiry = useExpiry(active, tasks, day);
  const urgentDaily = daily.filter(t => isWorkbuddy(t.site) && expiry.get(t.id) === 0);
  const issues = expiredSites.length + urgentDaily.length;
  const affected = expiredSites.reduce((sum, site) => sum + site.linked.length, urgentDaily.length);
  const onlyExpired = issuesOnly && issues > 0;
  const bindingLabels = useMemo(() => {
    const latest = new Map<string, RunRecord>();
    for (const record of logs) {
      if (record.binding_id && record.checkin && (latest.get(record.binding_id)?.time ?? "") < record.time) latest.set(record.binding_id, record);
    }
    return latest;
  }, [logs]);
  const dailyIdentity = (task: TaskConfig) => {
    const binding = dailyBindings[task.id] || (task.kind === "daily-checkin" ? task.binding_id : undefined);
    // 重新授权后旧回执属于原绑定，不能拿来充当新账号的身份。
    return binding ? bindingLabels.get(binding)?.checkin?.account : undefined;
  };
  const { groups, byBinding } = useMemo(() => {
    const groups = accountUsage(logs, day, { tasks, connections });
    const byBinding = new Map<string, (typeof groups)[number]>();
    for (const group of groups) {
      for (const record of group.records) {
        if (record.binding_id && record.checkin && bindingLabels.get(record.binding_id)?.id === record.id) byBinding.set(record.binding_id, group);
      }
    }
    return { groups, byBinding };
  }, [logs, day, tasks, connections, bindingLabels]);
  const visibleDaily = (onlyExpired ? urgentDaily : daily).filter(t => matches(dailySite[t.site], t.name, dailyIdentity(t) || ""));
  const visibleSites = (onlyExpired ? expiredSites : sites).filter(({ connection, linked }) =>
    matches(templates.find(t => t.id === connection.template)?.label ?? connection.template, connection.account_label, ...linked.map(t => t.name)));
  const visibleAccounts = accounts.filter(a => matches("Zepp Life", maskUser(a.user), ...(zepp ?? []).filter(t => t.account_id === a.id).map(t => t.name)));
  const visibleEnabledAccounts = visibleAccounts.filter(account => account.enabled).length;

  function related(list: TaskConfig[]) {
    return list.length ? list.map(task => (
      <div className="related-task" key={task.id}>
        {onViewTask ? <button className="secondary-link" onClick={() => onViewTask(task.id)}>{task.name}</button> : task.name}
        <small className={task.cloud ? "secondary-blue" : ""}> · {task.cloud ? "云端" : "本机"}{!task.enabled && " · 已暂停"}</small>
      </div>
    )) : <small>暂无关联任务</small>;
  }

  return (
    <>
      <section className="secondary" id="view-accounts" hidden={!active} aria-labelledby="accounts-heading">
        <div className="page-head">
          <div>
            <h1 className="workspace-title" id="accounts-heading">账号与授权</h1>
            <p className="page-lead">集中检查任务账号和站点授权，异常项可以直接重新授权。</p>
          </div>
          <div className="page-actions">
            <button className="btn btn-primary" aria-haspopup="dialog" onClick={onOpenAdd}>
              <Plus size={16} aria-hidden="true" />添加账号
            </button>
          </div>
        </div>
        {(query || daily.length + sites.length + accounts.length > 0) && <div className="task-list-toolbar account-toolbar">
          <label className="task-search"><Search size={15} aria-hidden="true" />
            <input type="search" aria-label="搜索账号或关联任务" placeholder="搜索账号或关联任务" value={query} onChange={e => setQuery(e.target.value)} />
          </label>
          {issues > 0 && <button className="btn btn-ghost btn-sm" aria-pressed={onlyExpired} onClick={() => setIssuesOnly(!issuesOnly)}>
            <CircleAlert size={14} aria-hidden="true" />{onlyExpired ? "查看全部" : "只看异常"}
          </button>}
          {term && !visibleDaily.length && !visibleSites.length && !visibleAccounts.length && <small role="status">没有匹配的账号</small>}
          {term && !visibleDaily.length && !visibleSites.length && !visibleAccounts.length && <button className="btn btn-ghost btn-sm" type="button" onClick={() => { setQuery(""); setIssuesOnly(false); }}>清除搜索</button>}
        </div>}
        {issues > 0 && (
          <div className="secondary-alert">
            <CircleAlert size={16} aria-hidden="true" />
            <span>{issues} 个授权需检查，影响 {affected} 项任务</span>
          </div>
        )}
        {binding && <div className="secondary-line" role="status">
          正在等待 {binding.site} 授权
          {onCancelBind && <button className="btn btn-ghost btn-sm" onClick={onCancelBind}>取消授权</button>}
        </div>}
        {visibleSites.length > 0 && <>
          <h2 className="secondary-heading" id="account-site-auth">站点授权 · {visibleSites.length}</h2>
          <div className="panel">
            {visibleSites.map(({ connection, linked, expired }) => {
              const confirming = confirmRemoveConnection === connection.id;
              const template = templates.find(t => t.id === connection.template);
              // AgentRouter 绑定后即可按计划自动执行，不再需要跨日验收
              const pending = connection.template !== "agentrouter.daily-login" && connection.verification && !connection.verification.verified_day;
              return (
                <article className="site-account" key={connection.id} data-connection-id={connection.id}>
                  <div>
                    <div className="secondary-line">
                      {siteBrand(connection.template) && <SiteLogo brand={siteBrand(connection.template)!} size="sm" />}
                      <strong>{template?.label ?? connection.template} · {connection.account_label || "账号未获取"}</strong>
                      <span className={"secondary-badge " + (expired ? "is-error" : pending ? "warn" : "ok")}>
                        {expired ? <CircleAlert size={14} /> : <ShieldCheck size={14} />}
                        {expired ? "需重新授权" : pending ? "待跨日验证" : "已授权"}
                      </span>
                    </div>
                    {related(linked)}
                    {confirming && <p className="is-error" role="alert">将清除站点登录状态，{linked.length} 项关联任务会保留并等待授权。</p>}
                  </div>
                  <div className="secondary-line">
                    {expired && linked.length > 0 && onBind && <button className="btn btn-primary btn-sm" disabled={!!binding}
                      onClick={() => onBind(linked[0], "reauth")}>重新授权</button>}
                    {!linked.length && onCreateTaskFor && <button className="btn btn-ghost btn-sm" disabled={!!binding}
                      onClick={() => onCreateTaskFor(connection)}>创建签到任务</button>}
                    {onRemoveConnection && <button className={"btn btn-sm " + (confirming ? "btn-danger" : "btn-ghost")} disabled={!!binding}
                      onClick={() => onRemoveConnection(connection)}>{confirming ? "确认解除授权" : "解绑"}</button>}
                  </div>
                </article>
              );
            })}
          </div>
        </>}
        {visibleDaily.length > 0 && <>
          <h2 className="secondary-heading" id="account-task-bound">签到账号 · {visibleDaily.length}</h2>
          <div className="workspace-assets panel">{visibleDaily.map(task => {
            const binding = dailyBindings[task.id] || task.binding_id;
            const group = binding ? byBinding.get(binding) : undefined;
            const identity = dailyIdentity(task);
            const { credits, amount, readAt } = accountBalance(group?.records ?? []);
            const updated = readAt?.startsWith(day) ? readAt.slice(11, 16) : readAt?.slice(0, 16);
            const rewards = Array.from(group?.rewards ?? []);
            const workbuddy = isWorkbuddy(task.site);
            const days = expiry.get(task.id);
            return <DailyRow key={task.id} records={group?.records} day={day}>
              <summary>
                {siteBrand(task.site) ? <SiteLogo brand={siteBrand(task.site)!} /> : <Gift size={18} />}
                <span><b>{task.name}</b><small>{task.cloud ? <Cloud size={13} /> : <Monitor size={13} />}
                  {task.cloud ? "云端" : "本地"} · {task.enabled ? task.schedule.times.join(" / ") || "未设时间" : "已暂停"}</small>
                  {identity && !task.name.includes(identity) && <small>{identity}</small>}
                  {/* 后端只返回剩余的完整天数，0 不能证明已经过期。 */}
                  {workbuddy && days != null && <small className="account-expiry" data-expiring={days <= 3}>
                    {days === 0 ? "登录授权不足 1 天或已到期" : "登录授权还剩 " + days + " 天"}
                  </small>}</span>
                <span><small>今日获得</small>{rewards.length ? rewards.map(([unit, value]) =>
                  <b key={unit} className="workspace-plus">{value.today > 0 && "+"}{value.today.toLocaleString("zh-CN")} {unit}</b>) : "—"}</span>
                <span><small>{credits ? "剩余积分" : "最近余额"}{updated && " · " + updated}</small>
                  <b>{credits ? creditText(credits.remaining) : amount ?? "—"}</b></span>
                <ChevronDown size={15} />
              </summary>
              <div className="workspace-detail">
                <div><p className="account-login-label">{dailySite[task.site]} · 账号标识：{identity || "首次执行后显示账号回执"}</p>
                  {workbuddy && task.cloud && <p>更新授权前，请先在计划中切回本地。</p>}
                  {credits && <p>积分更新于 {readAt} · 积分有效期未返回</p>}
                  {rewards.map(([unit, value]) => <p key={unit}>近期 7 天 +{value.week.toLocaleString("zh-CN")} {unit}</p>)}
                  <p>本机保留 {group?.totalRuns ?? 0} 条记录</p>
                </div>
                <div>
                  {workbuddy && !task.cloud && <button className="btn btn-sm btn-ghost" onClick={() => onAddDaily(task.site, task.id)}>更新授权</button>}
                  {group && onViewLog && <button className="btn btn-sm btn-ghost" onClick={() => onViewLog(group.latest.id)}>执行明细</button>}
                  {onViewTask && <button className="btn btn-sm btn-ghost" onClick={() => onViewTask(task.id)}>查看计划</button>}
                </div>
              </div>
            </DailyRow>;
          })}</div>
        </>}
        {!onlyExpired && logs.length > 0 && <details className="account-history">
          <summary>全部账号统计与历史记录</summary>
          <AccountAssets accounts={groups} query={query} onViewLog={onViewLog} />
        </details>}
        {!onlyExpired && (!term || visibleAccounts.length > 0) && <>
        <h2 className="secondary-heading" id="account-zepp">Zepp Life · {visibleEnabledAccounts} / {visibleAccounts.length} 已启用</h2>
        <div className="panel account-list">
          {accounts.length === 0 && !showAdd && (
            <div className="empty">
              <UsersRound size={24} aria-hidden="true" />
              <strong>还没有账号</strong>
              <span>添加 Zepp Life 账号后即可执行刷步任务。</span>
              <ZeppSteps compact />
              <button className="btn btn-primary btn-sm" onClick={onOpenAdd}>
                <Plus size={14} aria-hidden="true" />添加账号
              </button>
            </div>
          )}
          {visibleAccounts.map((account) => {
            const name = maskUser(account.user);
            const bound = (zepp ?? []).filter(t => t.account_id === account.id);
            return (
              <div className="account" key={account.id}>
                <div className="account-identity">
                  <SiteLogo brand={siteBrand("zepp")!} size="sm" />
                  <div>
                    <strong>{name}</strong> <small>{account.enabled ? "已启用" : "已停用"}</small>
                    {(account.enabled || bound.length > 0) && related(bound)}
                  </div>
                </div>
                {passwordEdit === account.user ? (
                  <div className="account-password-editor">
                    <PasswordField
                      visible={passwordVisible}
                      onToggle={() => setPasswordVisible((v) => !v)}
                      inputClassName="inline-pwd"
                      aria-label={`新密码 ${name}`}
                      placeholder="输入新密码"
                      autoComplete="new-password"
                      value={passwordDraft}
                      disabled={passwordBusy}
                      onChange={(event) => setPasswordDraft(event.target.value)}
                      onKeyDown={(event) => {
                        if (event.key === "Enter") {
                          event.preventDefault();
                          void savePassword(account.user);
                        }
                        if (event.key === "Escape") cancelPasswordEdit();
                      }}
                    />
                    <div className="account-password-actions">
                      <button type="button" className="btn btn-primary btn-sm"
                        disabled={!passwordDraft || passwordBusy}
                        onClick={() => void savePassword(account.user)}>
                        {passwordBusy ? "保存中…" : "保存密码"}
                      </button>
                      <button type="button" className="btn btn-ghost btn-sm" disabled={passwordBusy} onClick={cancelPasswordEdit}>
                        取消
                      </button>
                    </div>
                  </div>
                ) : (
                  <div className="account-password">
                    {passwordSaved === account.user ? (
                      <span className="password-saved" role="status"><Check size={14} aria-hidden="true" />已保存</span>
                    ) : (
                      <span className="password-mask">•••••• 已保存</span>
                    )}
                    <button type="button" className="btn btn-ghost btn-sm" onClick={() => startPasswordEdit(account.user)}>
                      修改密码
                    </button>
                  </div>
                )}
                <div className="account-controls">
                  <label className="switch">
                    <input
                      type="checkbox"
                      role="switch"
                      aria-label={`启用账号 ${name}`}
                      checked={account.enabled}
                      onChange={(event) => onToggle(account.user, event.target.checked)}
                    />
                    <span className="track" />
                  </label>
                  {confirmRemove === account.user ? (
                    <button
                      className="btn btn-danger btn-sm"
                      title="确认移除账号"
                      aria-label={`确认移除账号 ${name}`}
                      onClick={() => onRemove(account.user)}
                    >
                      确认移除
                    </button>
                  ) : (
                    <button
                      className="icon-btn icon-danger"
                      aria-label={`移除账号 ${name}`}
                      title="移除账号"
                      onClick={() => onRemove(account.user)}
                    >
                      <Trash2 size={16} aria-hidden="true" />
                    </button>
                  )}
                </div>
                {confirmRemove === account.user && <div className="account-impact is-error" role="alert">
                  将清除 {name} 的登录缓存。{bound.length > 0 && "影响 " + bound.length + " 项刷步任务，任务将保留。"}
                </div>}
              </div>
            );
          })}
        </div>
        <p className="info-line">
          <Info size={16} aria-hidden="true" />
          <span>在 Zepp Life App「我的 → 第三方接入」绑定微信或支付宝后，步数才能同步到运动页；虚拟测试设备会在首次刷步时自动绑定。移除账号会同时清除其登录缓存。</span>
        </p>
        </>}
      </section>

      {showAdd && (
        <AccountAddModal
          user={draftUser}
          password={draftPassword}
          onUser={onDraftUser}
          onPassword={onDraftPassword}
          onAdd={onAdd}
          onClose={onCloseAdd}
          onAddDaily={onAddDaily}
          onAddWebsite={onAddWebsite}
        />
      )}
    </>
  );
}
