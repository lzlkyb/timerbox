import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { usePageScene } from "../../agent/pageCompanion";
import "./secondary.css";
import "./accounts.css";
import { Check, CircleAlert, ShieldCheck, History, Plus, Trash2, UsersRound, Search, Gift, Cloud, Monitor, ChevronDown, Ellipsis, Unlink, SearchX, X } from "lucide-react";
import { api, maskUser, type Account, type BindProgress, type DailySite, type RunRecord, type SiteCheckinTask, type SiteConnection, type SiteTemplate, type TaskConfig } from "../../api";
import AccountAddModal from "./AccountAddModal";
import SiteLogo from "../../brand/SiteLogo";
import { siteBrand } from "../../brand/sites";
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

function AccountMore({ label, children }: { label: string; children: ReactNode }) {
  return <details className="account-more" name="account-actions"
    onBlur={e => { if (!e.currentTarget.contains(e.relatedTarget)) e.currentTarget.open = false; }}
    onKeyDown={e => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopPropagation();
      e.currentTarget.open = false;
      e.currentTarget.querySelector("summary")?.focus();
    }}>
    <summary className="icon-btn" title="更多操作" aria-label={"更多操作 " + label}><Ellipsis size={18} aria-hidden="true" /></summary>
    {children}
  </details>;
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
  const [historyOpen, setHistoryOpen] = useState(false);
  const [query, setQuery] = useState("");
  const searchRef = useRef<HTMLInputElement>(null);
  const [passwordEdit, setPasswordEdit] = useState<string | null>(null);
  const [passwordDraft, setPasswordDraft] = useState("");
  const [passwordVisible, setPasswordVisible] = useState(false);
  const [passwordSaved, setPasswordSaved] = useState<string | null>(null);
  const [passwordBusy, setPasswordBusy] = useState(false);
  const [passwordFailed, setPasswordFailed] = useState(false);
  const editRow = useRef<HTMLElement | null>(null);
  const reauthStarted = useRef<string | null>(null);
  useLayoutEffect(() => {
    if (passwordEdit !== null || !editRow.current) return;
    // 保存期间用户可能已转去搜索或切页，只有焦点随编辑区卸载时才还给原按钮。
    if (active && document.activeElement === document.body) editRow.current.querySelector<HTMLButtonElement>(".account-password button")?.focus();
    editRow.current = null;
  }, [active, passwordEdit]);
  useEffect(() => {
    if (!passwordSaved) return;
    const timer = window.setTimeout(() => setPasswordSaved(null), 2400);
    return () => window.clearTimeout(timer);
  }, [passwordSaved]);
  function startPasswordEdit(user: string, button: HTMLButtonElement) {
    editRow.current = button.closest(".account");
    setPasswordEdit(user);
    setPasswordDraft("");
    setPasswordVisible(false);
    setPasswordSaved(null);
    setPasswordFailed(false);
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
    setPasswordFailed(false);
    try {
      const ok = await onSavePassword(user, value);
      if (ok === false) {
        setPasswordFailed(true);
        return;
      }
      cancelPasswordEdit();
      setPasswordSaved(user);
    } catch {
      setPasswordFailed(true);
    } finally {
      setPasswordBusy(false);
    }
  }
  const term = query.trim().toLowerCase();
  const matches = (...values: string[]) => values.some(value => value.toLowerCase().includes(term));
  const daily = tasks?.filter(t => t.kind === "daily-checkin") ?? [];
  const dailySite: Record<DailySite, string> = { workbuddy: "WorkBuddy", "workbuddy-ai": "WorkBuddy 国际版", xingchi: "星驰 API", minimax: "MiniMax Code", modelscope: "魔搭 ModelScope", agentrouter: "AgentRouter", "agentrouter-claim": "AgentRouter" };
  const zepp = tasks?.filter(t => t.kind === "zepp-step") ?? [];
  // 脱敏标签可能相同，只按授权 ID 合并同一个站点账号的任务。
  const sites = connections.map(connection => {
    const linked = tasks?.filter((t): t is SiteCheckinTask => t.kind === "site-checkin" && t.connection === connection.id) ?? [];
    const expired = connection.auth_state !== "ok" || linked.some(t => connection.paused_tasks.includes(t.id));
    const platform = templates.find(t => t.id === connection.template)?.label ?? connection.template;
    return { connection, linked, expired, platform };
  });
  useEffect(() => {
    if (!active || !focusConnectionId || reauthStarted.current === focusConnectionId) return;
    const site = sites.find(item => item.connection.id === focusConnectionId);
    if (!site) return;
    // 玥玥跳转的目标可能被上次的搜索或异常筛选隐藏，等列表恢复再定位。
    if (query || issuesOnly || historyOpen) {
      setQuery("");
      setIssuesOnly(false);
      setHistoryOpen(false);
      return;
    }
    Array.from(document.querySelectorAll<HTMLElement>("[data-connection-id]"))
      .find(element => element.dataset.connectionId === focusConnectionId)
      ?.scrollIntoView({ block: "center" });
    reauthStarted.current = focusConnectionId;
    if (site.linked.length) onBind?.(site.linked[0], "reauth");
  }, [active, focusConnectionId, onBind, sites, query, issuesOnly, historyOpen]);
  const expiredSites = sites.filter(site => site.expired);
  const day = useLocalDay();
  const expiry = useExpiry(active, tasks, day);
  const urgentDaily = new Set(daily.filter(t => isWorkbuddy(t.site) && expiry.get(t.id) === 0));
  const issues = expiredSites.length + urgentDaily.size;
  usePageScene(active, "accounts", binding ? "binding" : issues ? "authorization" : "accounts",
    String(issues), !binding && issues ? issues + " 个授权需检查" : undefined);
  const affected = expiredSites.reduce((sum, site) => sum + site.linked.length, urgentDaily.size);
  const onlyExpired = issuesOnly && issues > 0;
  const accountCount = daily.length + sites.length + accounts.length;
  const previousCount = useRef(accountCount);
  useEffect(() => {
    // 打开或取消添加时保留当前结果，实际增加账号后再解除遮挡新行的筛选。
    if (active && (accountCount > previousCount.current || !accountCount)) {
      setQuery("");
      setHistoryOpen(false);
      setIssuesOnly(false);
    }
    previousCount.current = accountCount;
  }, [active, accountCount]);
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
  const hasAccounts = accountCount > 0;
  const showHistory = historyOpen && groups.length > 0;
  const authorizations = [
    ...sites.filter(({ platform, connection, linked }) => matches(platform, connection.account_label, ...linked.map(t => t.name))),
    ...daily.filter(t => matches(dailySite[t.site], t.name, dailyIdentity(t) || ""))
      .map(task => ({ task, expired: urgentDaily.has(task) })),
  ].filter(item => !onlyExpired || item.expired).sort((a, b) => Number(b.expired) - Number(a.expired));
  // 筛选结果和空态共用同一份列表，避免隐藏的刷步账号被计入异常搜索结果。
  const visibleAccounts = onlyExpired ? [] : accounts.map(account => ({
    account, bound: zepp.filter(t => t.account_id === account.id),
  })).filter(({ account, bound }) => matches("Zepp Life", maskUser(account.user), ...bound.map(t => t.name)));
  const visibleEnabledAccounts = visibleAccounts.filter(({ account }) => account.enabled).length;
  const noMatches = hasAccounts && !authorizations.length && !visibleAccounts.length;

  function clearSearch() {
    setQuery("");
    searchRef.current?.focus();
  }

  function related(list: TaskConfig[]) {
    return list.length ? list.map(task => (
      <div className="related-task" key={task.id}>
        {onViewTask ? <button className="secondary-link" onClick={() => onViewTask(task.id)}>{task.name}</button> : task.name}
        <small className={task.cloud ? "secondary-blue" : ""}> · {task.cloud ? "云端" : "本机"}{!task.enabled && " · 已暂停"}</small>
      </div>
    )) : <small>暂无关联任务</small>;
  }

  function dailyRow(task: (typeof daily)[number], urgent: boolean) {
    const binding = dailyBindings[task.id] || task.binding_id;
    const group = binding ? byBinding.get(binding) : undefined;
    const identity = dailyIdentity(task);
    const { credits, amount, readAt } = accountBalance(group?.records ?? []);
    const updated = readAt?.startsWith(day) ? readAt.slice(11, 16) : readAt?.slice(0, 16);
    const rewards = Array.from(group?.rewards ?? []);
    const workbuddy = isWorkbuddy(task.site);
    const days = expiry.get(task.id);
    const platform = dailySite[task.site];
    return <div className="workspace-assets account-row" key={"daily-" + task.id}>
      <DailyRow records={group?.records} day={day}>
        <summary>
          {siteBrand(task.site) ? <SiteLogo brand={siteBrand(task.site)!} size="sm" /> : <Gift size={18} />}
          <span><b>{platform}{identity && " · " + identity}</b><small>{task.cloud ? <Cloud size={13} /> : <Monitor size={13} />}
            {task.name} · {task.cloud ? "云端" : "本机"} · {task.enabled ? task.schedule.times.join(" / ") || "未设时间" : "已暂停"}</small>
            {/* 后端只返回剩余的完整天数，0 不能证明已经过期。 */}
            {workbuddy && days != null && <small className="account-expiry" data-expiring={days <= 3}>
              {days === 0 ? "登录授权不足 1 天或已到期" : "登录授权还剩 " + days + " 天"}
              {urgent && task.cloud && "，请先切回本机"}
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
            {workbuddy && !urgent && !task.cloud && <button className="btn btn-sm btn-ghost" onClick={() => onAddDaily(task.site, task.id)}>更新授权</button>}
            {group && onViewLog && <button className="btn btn-sm btn-ghost" onClick={() => onViewLog(group.latest.id)}>执行明细</button>}
            {onViewTask && !(urgent && task.cloud) && <button className="btn btn-sm btn-ghost" onClick={() => onViewTask(task.id)}>查看计划</button>}
          </div>
        </div>
      </DailyRow>
      {urgent && !task.cloud && <button className="btn btn-sm btn-primary" onClick={() => onAddDaily(task.site, task.id)}>更新授权</button>}
      {urgent && task.cloud && onViewTask && <button className="btn btn-sm btn-ghost" onClick={() => onViewTask(task.id)}>查看计划</button>}
    </div>;
  }

  const addButton = <button className="btn btn-primary" aria-haspopup="dialog" onClick={onOpenAdd}>
    <Plus size={16} aria-hidden="true" />添加账号
  </button>;

  return (
    <>
      <section className="secondary" id="view-accounts" hidden={!active} aria-labelledby="accounts-heading">
        <div className="page-head">
          <h1 className="workspace-title" id="accounts-heading">账号与授权</h1>
          <div className="page-actions">
            {groups.length > 0 && <button className="btn btn-ghost" aria-controls="account-history" aria-expanded={showHistory}
              onClick={() => { setIssuesOnly(false); setHistoryOpen(!historyOpen); }}>
              <History size={15} aria-hidden="true" />{showHistory ? "返回账号" : "统计与历史"}<ChevronDown size={14} aria-hidden="true" />
            </button>}
            {hasAccounts && addButton}
          </div>
        </div>
        {(hasAccounts || showHistory) && <div className="task-list-toolbar account-toolbar">
          <div className="task-search"><Search size={15} aria-hidden="true" />
            <input ref={searchRef} type="search" aria-label="搜索账号或关联任务" placeholder="搜索平台、账号或关联任务"
              value={query} onChange={e => setQuery(e.target.value)} />
            {query && (showHistory || !noMatches) && <button className="icon-btn" aria-label="清除搜索" onClick={clearSearch}><X size={14} aria-hidden="true" /></button>}
          </div>
          {issues > 0 && <div className="account-issues">
            <span>{issues} 个授权需检查，影响 {affected} 项任务</span>
            <button className="btn btn-ghost btn-sm" aria-pressed={onlyExpired}
              onClick={() => { setHistoryOpen(false); setIssuesOnly(!onlyExpired); }}>
              <CircleAlert size={14} aria-hidden="true" />{onlyExpired ? "查看全部" : "只看异常"}
            </button>
          </div>}
        </div>}
        {groups.length > 0 && <div id="account-history" hidden={!showHistory}>
          <AccountAssets accounts={groups} query={query} onViewLog={onViewLog} />
        </div>}
        {binding && <div className="secondary-line" role="status">
          正在等待 {binding.site} 授权
          {onCancelBind && <button className="btn btn-ghost btn-sm" onClick={onCancelBind}>取消授权</button>}
        </div>}
        {!showHistory && <>
          {!hasAccounts && <div className="empty panel account-empty">
            <UsersRound size={28} aria-hidden="true" />
            <strong>还没有账号</strong>
            <span>添加签到或刷步账号，也可以直接授权网站。</span>
            {addButton}
          </div>}
          {noMatches && <div className="empty panel account-no-results" role="status">
            <SearchX size={24} aria-hidden="true" />
            <strong>{onlyExpired ? "没有匹配的异常账号" : "没有匹配的账号"}</strong>
            <span>{onlyExpired ? "点击「查看全部」可在所有账号中搜索。" : "可以换个平台名称、账号或关联任务再试。"}</span>
            <button className="btn btn-ghost btn-sm" onClick={clearSearch}>清除搜索</button>
          </div>}
          {authorizations.length > 0 && <>
            <h2 className="secondary-heading" id="account-site-auth">站点授权 · {authorizations.length}</h2>
            <div className="panel account-list">
              {authorizations.map(item => {
                if ("task" in item) return dailyRow(item.task, item.expired);
                const { connection, linked, expired, platform } = item;
                const confirming = confirmRemoveConnection === connection.id;
                // AgentRouter 绑定后即可按计划自动执行，不再需要跨日验收
                const pending = connection.template !== "agentrouter.daily-login" && connection.verification && !connection.verification.verified_day;
                return (
                  <article className="site-account account-row" key={"site-" + connection.id} data-connection-id={connection.id}>
                    <div className="account-identity">
                      {siteBrand(connection.template) ? <SiteLogo brand={siteBrand(connection.template)!} size="sm" /> : <ShieldCheck size={20} />}
                      <div>
                        <div className="secondary-line">
                          <strong>{platform} · {connection.account_label || "账号未获取"}</strong>
                          <span className={"secondary-badge " + (expired ? "is-error" : pending ? "warn" : "ok")}>
                            {expired ? <CircleAlert size={14} /> : <ShieldCheck size={14} />}
                            {expired ? "需重新授权" : pending ? "待跨日验证" : "已授权"}
                          </span>
                        </div>
                        {related(linked)}
                      </div>
                    </div>
                    <div className="secondary-line">
                      {expired && linked.length > 0 && onBind && <button className="btn btn-primary btn-sm" disabled={!!binding}
                        onClick={() => onBind(linked[0], "reauth")}>重新授权</button>}
                      {!linked.length && onCreateTaskFor && <button className="btn btn-ghost btn-sm" disabled={!!binding}
                        onClick={() => onCreateTaskFor(connection)}>创建签到任务</button>}
                      {onRemoveConnection && !confirming && <AccountMore label={connection.account_label || connection.template}>
                        <button disabled={!!binding} onClick={() => onRemoveConnection(connection)}><Unlink size={15} aria-hidden="true" />解绑</button>
                      </AccountMore>}
                    </div>
                    {confirming && onRemoveConnection && <div className="account-impact is-error" role="alert">
                      <span>将清除站点登录状态。{linked.length > 0 && linked.length + " 项关联任务会保留并等待授权。"}</span>
                      <button className="btn btn-danger btn-sm" disabled={!!binding} onClick={() => onRemoveConnection(connection)}>确认解除授权</button>
                    </div>}
                  </article>
                );
              })}
            </div>
          </>}
          {visibleAccounts.length > 0 && <>
            <h2 className="secondary-heading" id="account-zepp">刷步账号 · Zepp Life · {visibleEnabledAccounts} / {visibleAccounts.length} 已启用</h2>
            <div className="panel account-list">
              {visibleAccounts.map(({ account, bound }) => {
                const name = maskUser(account.user);
                const editing = passwordEdit === account.user;
                const confirming = confirmRemove === account.user;
                return (
                  <div className="account account-row" key={account.id}>
                    <div className="account-identity">
                      <SiteLogo brand={siteBrand("zepp")!} size="sm" />
                      <div>
                        <div className="secondary-line">
                          <strong>{name}</strong>
                          <span className={"secondary-badge" + (account.enabled ? " ok" : "")}>{account.enabled ? "已启用" : "已停用"}</span>
                        </div>
                        {related(bound)}
                      </div>
                    </div>
                    {!editing && !confirming && <div className="account-controls">
                      <div className="account-password">
                        {passwordSaved === account.user ? (
                          <span className="password-saved" role="status"><Check size={14} aria-hidden="true" />已保存</span>
                        ) : (
                          <span className="password-mask">•••• 已保存</span>
                        )}
                        <button type="button" className="btn btn-ghost btn-sm" disabled={passwordBusy} onClick={event => startPasswordEdit(account.user, event.currentTarget)}>
                          修改密码
                        </button>
                      </div>
                      <label className="switch">
                        <input type="checkbox" role="switch" aria-label={"启用账号 " + name} checked={account.enabled}
                          onChange={(event) => onToggle(account.user, event.target.checked)} />
                        <span className="track" />
                      </label>
                      <AccountMore label={name}>
                        <button aria-label={"移除账号 " + name} title="移除账号" disabled={passwordBusy}
                          onClick={() => onRemove(account.user)}><Trash2 size={15} aria-hidden="true" />移除账号</button>
                      </AccountMore>
                    </div>}
                    {editing && (
                      <div className="account-password-editor" role="group" aria-label={"修改密码 " + name} aria-busy={passwordBusy}
                        onKeyDown={event => {
                          if (event.key !== "Escape" || event.nativeEvent.isComposing || passwordBusy) return;
                          event.preventDefault();
                          event.stopPropagation();
                          cancelPasswordEdit();
                        }}>
                        <PasswordField
                          autoFocus
                          visible={passwordVisible}
                          toggleDisabled={passwordBusy}
                          onToggle={() => setPasswordVisible((v) => !v)}
                          inputClassName="inline-pwd"
                          aria-label={`新密码 ${name}`}
                          aria-describedby={passwordFailed ? "account-password-error" : undefined}
                          placeholder="输入新密码"
                          autoComplete="new-password"
                          value={passwordDraft}
                          disabled={passwordBusy}
                          onChange={(event) => { setPasswordDraft(event.target.value); setPasswordFailed(false); }}
                          onKeyDown={(event) => {
                            if (event.key === "Enter" && !event.nativeEvent.isComposing) {
                              event.preventDefault();
                              void savePassword(account.user);
                            }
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
                        {passwordFailed && <span className="account-password-error" id="account-password-error" role="alert">
                          <CircleAlert size={15} aria-hidden="true" />密码未保存。已保留输入内容，请重试。
                        </span>}
                      </div>
                    )}
                    {confirming && <div className="account-impact is-error" role="alert">
                      <span>将清除 {name} 的登录缓存。{bound.length > 0 && "影响 " + bound.length + " 项刷步任务，任务将保留。"}</span>
                      <button className="btn btn-danger btn-sm" title="确认移除账号" aria-label={"确认移除账号 " + name}
                        disabled={passwordBusy} onClick={() => onRemove(account.user)}>确认移除</button>
                    </div>}
                  </div>
                );
              })}
            </div>
          </>}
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
