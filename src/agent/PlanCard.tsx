import { useEffect, useRef, useState } from "react";
import { ArrowRight, Check, CircleAlert, Clock3, Loader2, Play, Plus, RotateCcw, Settings2, Sparkles, X } from "lucide-react";
import { maskUser, type Account } from "../api";
import type { AgentChange, AgentStep, TaskCreateArgs, TaskEditValues, TaskUpdateArgs } from "../api/agent";
import { previewSchedule } from "../timeEditor";
import type { PlanLike, RuntimeLike } from "./types";

/** 计划卡现在处于哪一步 */
export type PlanPhase = "open" | "running" | "succeeded" | "failed" | "uncertain" | "cancelled" | "expired";

const SOURCE: Record<AgentChange["source"], string> = { user: "来自你的说明", existing: "现有值", default: "默认值", inferred: "AI 推断", pending: "待确认" };
const RISK: Record<PlanLike["risk"], string> = { readonly: "只读", reversible: "可撤销", write: "写入", external: "有副作用", high: "高风险" };
const TOOL: Record<string, { label: string; goal: string; confirm: string; cancel: string }> = {
  "task.create": { label: "操作计划", goal: "我理解的目标", confirm: "确认并启用", cancel: "先不创建" },
  "task.run": { label: "执行计划", goal: "这次要做的", confirm: "确认执行", cancel: "再想想" },
  "task.update": { label: "修改计划", goal: "这次要改的", confirm: "保存修改", cancel: "先不改" },
  "task.duplicate": { label: "复制计划", goal: "这次要复制的", confirm: "确认复制", cancel: "再想想" },
  "task.delete": { label: "删除计划", goal: "这次要删除的", confirm: "确认删除", cancel: "保留任务" },
  "account.set_enabled": { label: "账号计划", goal: "这次要调整的", confirm: "保存修改", cancel: "先不改" },
  "settings.update": { label: "设置计划", goal: "这次要调整的", confirm: "保存修改", cancel: "先不改" },
  "task.create_checkin": { label: "签到任务计划", goal: "这次要创建的", confirm: "确认创建", cancel: "再想想" },
  "task.set_execution_target": { label: "执行位置计划", goal: "这次要调整的", confirm: "确认切换", cancel: "再想想" },
  "cloud.sync": { label: "云端同步计划", goal: "这次要执行的", confirm: "确认同步", cancel: "再想想" },
  "cloud.retry_credentials": { label: "凭据重试计划", goal: "这次要执行的", confirm: "确认重试", cancel: "再想想" },
  "cloud.trigger": { label: "云端执行计划", goal: "这次要执行的", confirm: "确认执行", cancel: "再想想" },
  "task.run_batch": { label: "批量执行计划", goal: "这次要执行的", confirm: "确认执行", cancel: "再想想" },
  "credential.reauthorize": { label: "重新授权计划", goal: "这次要打开的", confirm: "打开授权入口", cancel: "再想想" },
};
const weekdayLabels = ["日", "一", "二", "三", "四", "五", "六"];
/** 和运行时校验时的整理方式一致：时间去重排序，星期排序 */
const sameArgs = (a: TaskCreateArgs | TaskEditValues, b: TaskCreateArgs | TaskEditValues) => {
  const enabled = (value: TaskCreateArgs | TaskEditValues) => "enabled" in value ? value.enabled : undefined;
  return JSON.stringify([a.name.trim(), a.accountRefs, [...new Set(a.times.map(time => time.trim()))].sort(), [...a.weekdays].sort(), a.jitterMins, enabled(a)])
    === JSON.stringify([b.name.trim(), b.accountRefs, [...new Set(b.times.map(time => time.trim()))].sort(), [...b.weekdays].sort(), b.jitterMins, enabled(b)]);
};

/**
 * 时间线里的计划卡：目标、将改变的内容、每个字段的来源，确认区固定在卡片底部。
 * 创建任务时字段可以直接改，每改一次都重新校验；其它计划只展示变更前后。
 * 确认后卡片自己变成进度卡，走完四步，读到结果才算完成。
 */
export default function PlanCard({ plan, busy, onPreviewing, phase, steps, accounts, runtime, onPlan, onConfirm, onCancel, onLocate, onExpire }: {
  plan: PlanLike;
  busy?: boolean;
  onPreviewing?: (busy: boolean) => void;
  phase: PlanPhase;
  steps?: AgentStep[];
  accounts: Account[];
  runtime: Pick<RuntimeLike, "preview">;
  onPlan: (plan: PlanLike) => void;
  onConfirm: () => void;
  onCancel: () => void;
  onLocate: (taskId: string) => void;
  /** 计划倒计时走到头：外层把卡片标成已过期并松开「等你确认」 */
  onExpire?: () => void;
}) {
  const tool = TOOL[plan.tool] ?? { label: "操作计划", goal: "我理解的目标", confirm: "确认", cancel: "取消" };
  const creating = plan.tool === "task.create";
  const updating = plan.tool === "task.update";
  const accountEditable = creating || plan.changes.some(change => change.field === "account_refs");
  const statusChange = updating ? plan.changes.find(change => change.field === "enabled") : undefined;
  const taskId = creating ? "" : String((plan.args as { taskId?: string }).taskId ?? "");
  // 卡片上正在改的字段，确认前以它为准
  const [args, setArgs] = useState<TaskCreateArgs | TaskEditValues>(() => creating ? plan.args as TaskCreateArgs : plan.editable ?? { name: "", accountRefs: [], times: [], weekdays: [], jitterMins: 10, enabled: true });
  // 卡片上刚改出去、运行时还没回话的字段。比它早回来的计划不覆盖它，免得连点两下丢一次
  const previews = useRef(Promise.resolve());
  const [previewError, setPreviewError] = useState("");
  const [editing, setEditing] = useState(false);
  const optimistic = useRef<TaskCreateArgs | TaskEditValues | null>(null);
  useEffect(() => {
    if (plan.tool !== "task.create" && plan.tool !== "task.update") return;
    const incoming = plan.tool === "task.create" ? plan.args as TaskCreateArgs : plan.editable;
    if (!incoming) return;
    if (optimistic.current && !sameArgs(optimistic.current, incoming)) return;
    optimistic.current = null;
    setArgs(prev => prev === incoming ? prev : incoming);
  }, [plan]);
  // 随机延迟以计划里的值为准：用户没说就是运行时给的默认值
  const jitter = args.jitterMins ?? 10;
  const schedule = { times: args.times.filter(Boolean), weekdays: args.weekdays, jitter_mins: jitter };
  const next = args.times.length ? previewSchedule(schedule, new Date()) : null;
  const sourceOf = (field: string) => plan.changes.find(change => change.field === field)?.source ?? "default";
  const tag = (field: string) => <small className={"agent-source is-" + sourceOf(field)}>{SOURCE[sourceOf(field)]}</small>;

  function edit(patch: Partial<TaskCreateArgs | TaskEditValues>) {
    const updated = { ...args, ...patch };
    optimistic.current = updated;
    setArgs(updated);
    const previewArgs: TaskCreateArgs | TaskUpdateArgs = creating ? updated as TaskCreateArgs : {
      taskRef: (plan.args as { taskRef: string }).taskRef,
      taskId,
      name: updated.name,
      times: updated.times,
      weekdays: updated.weekdays,
      jitterMins: updated.jitterMins,
      ...(accountEditable ? { accountRefs: updated.accountRefs } : {}),
      enabled: (updated as TaskEditValues).enabled,
    };
    // 后端的预览会更新待确认计划，串行提交才能保证最终确认的是最后一次编辑。
    onPreviewing?.(true);
    setPreviewError("");
    previews.current = previews.current.then(async () => {
      if (optimistic.current !== updated) return;
      try {
        const next = await runtime.preview(plan.id, previewArgs);
        if (optimistic.current === updated) onPlan(next);
      } catch (error) {
        if (optimistic.current === updated) setPreviewError(String(error));
      } finally {
        if (optimistic.current === updated) {
          optimistic.current = null;
          onPreviewing?.(false);
        }
      }
    });
  }
  const toggleDay = (day: number) => edit({ weekdays: args.weekdays.includes(day) ? args.weekdays.filter(value => value !== day) : [...args.weekdays, day].sort() });

  const Icon = plan.tool === "task.run" ? Play : plan.tool === "task.update" ? Settings2 : Sparkles;
  // 计划到点失效：卡片自己数到点并通知外层把状态改成已过期，避免界面一直停在「等你确认」
  const expiresAt = typeof plan.expiresAt === "number" ? plan.expiresAt * 1000 : undefined;
  const [now, setNow] = useState(() => Date.now());
  const remaining = phase === "open" && expiresAt !== undefined ? expiresAt - now : null;
  const timedOut = remaining !== null && remaining <= 0;
  useEffect(() => {
    if (phase !== "open" || expiresAt === undefined || expiresAt <= Date.now()) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [phase, expiresAt]);
  useEffect(() => {
    if (!timedOut) return;
    onExpire?.();
  }, [timedOut]);
  const shownPhase: PlanPhase = timedOut && phase === "open" ? "expired" : phase;
  const closed = shownPhase === "succeeded" ? "is-resolved" : shownPhase === "failed" || shownPhase === "uncertain" ? "is-alert" : shownPhase === "cancelled" || shownPhase === "expired" ? "is-resolved" : "";
  const riskLabel = shownPhase === "open" ? RISK[plan.risk] + (creating ? " · 尚未保存" : " · 等你确认") : shownPhase === "cancelled" ? "已取消" : shownPhase === "expired" ? "已过期" : shownPhase === "succeeded" ? "已执行并核对" : shownPhase === "failed" ? "没有确认成功" : shownPhase === "uncertain" ? "结果待核对" : "执行中";
  const blocked = busy || !!optimistic.current || !!previewError || plan.missing.length > 0 || plan.issues.length > 0;
  const undo = updating && plan.goal.startsWith("撤销对");
  const confirmLabel = undo ? "确认撤销" : plan.tool === "task.delete" && plan.confirmationStep === 1 ? "再次确认删除" : tool.confirm;
  const showCountdown = remaining !== null && remaining > 0 && remaining <= 31 * 60 * 1000;
  const expiresText = !showCountdown ? null : remaining! >= 60_000 ? `${Math.ceil(remaining! / 60_000)} 分钟内有效` : `${Math.max(1, Math.ceil(remaining! / 1000))} 秒内有效`;

  return <div className={"agent-action-card agent-plan-card " + closed + (shownPhase === "open" ? " is-open" : "")} data-phase={shownPhase} data-tool={plan.tool}>
    <div className="agent-card-label"><span><Icon size={14}/>{undo ? "撤销修改" : tool.label}</span><span className={"agent-risk " + (plan.risk === "write" || plan.risk === "external" ? "medium" : shownPhase === "cancelled" || shownPhase === "succeeded" || shownPhase === "expired" ? "neutral" : "low")}>{riskLabel}</span></div>
    <strong>{plan.goal}</strong>

    {shownPhase === "running" || shownPhase === "succeeded" || shownPhase === "failed" || shownPhase === "uncertain"
      ? steps && <ol className="agent-stepper" aria-label="执行进度">
        {steps.map(step => <li key={step.key} className={"is-" + step.state}>
          <span className="agent-step-marker">{step.state === "done" ? <Check size={11}/> : step.state === "failed" ? <X size={11}/> : step.state === "active" ? <Loader2 size={11} className="agent-spin"/> : null}</span>
          <span><b>{step.title}</b>{step.detail && <small>{step.detail}</small>}</span>
        </li>)}
      </ol>
      : shownPhase === "cancelled"
        ? <p className="agent-resolved-note"><Check size={14}/>已取消。这次不会保存、不会执行，现有计划没有变化。</p>
        : shownPhase === "expired"
          ? <p className="agent-resolved-note"><CircleAlert size={14}/>计划已过期，这次不能确认了。需要的话让玥玥重新整理一份。</p>
          : <>
          {updating && <div className="yue-diff">
            {plan.changes.map(change => <div className="yue-change" key={change.field} data-field={change.field}><small>{change.label}</small><span>{change.before}</span><ArrowRight size={14}/><b>{change.after}</b></div>)}
            {plan.editable && !undo && <button type="button" className="agent-text-button" aria-expanded={editing} onClick={() => setEditing(!editing)}>{editing ? "收起编辑" : "编辑计划"}</button>}
          </div>}
          <p>{plan.impact.replace(/。$/, "")}。执行位置：{plan.location}。</p>

          {creating || updating ? <div className="agent-plan-fields" hidden={updating && !editing} inert={busy || undefined}>
            <label className="agent-field"><span>任务名称</span><input aria-label="任务名称" value={args.name} onChange={event => edit({ name: event.target.value })}/>{tag("name")}</label>
            {/* 账号可以多选：说「主账号和备用账号」时两个都算 */}
            {accountEditable && <div className="agent-field"><span>Zepp Life 账号</span><span className="agent-field-accounts">
              {accounts.map((account, index) => {
                const ref = "账号" + (index + 1);
                const picked = args.accountRefs.includes(ref);
                return <label key={account.id} className={"agent-account-option" + (picked ? " is-picked" : "") + (account.enabled ? "" : " is-disabled")}>
                  <input type="checkbox" checked={picked} disabled={!account.enabled} aria-label={(index === 0 ? "主账号" : "备用账号") + " " + maskUser(account.user)} onChange={() => edit({ accountRefs: picked ? args.accountRefs.filter(item => item !== ref) : [...args.accountRefs, ref] })}/>
                  <span>{index === 0 ? "主账号" : "备用账号"} · {maskUser(account.user)}{account.enabled ? "" : "（已停用）"}</span>
                </label>;
              })}
            </span>{tag("account_refs")}</div>}
            {statusChange && <div className="agent-field"><span>任务状态</span><span>{statusChange.before ?? "未设置"} → {statusChange.after}<small className={"agent-source is-" + statusChange.source}>{SOURCE[statusChange.source]}</small></span></div>}
            {/* 时间可以有多个：一天刷几次就是几个时点 */}
            <div className="agent-field"><span>执行时间</span><span className="agent-field-times">
              {args.times.map((time, index) => <span className="agent-field-time" key={index}>
                <input aria-label={"执行时间 " + (index + 1)} type="time" value={time} onChange={event => edit({ times: args.times.map((item, at) => at === index ? event.target.value : item).filter(Boolean) })}/>
                <button type="button" className="agent-text-button" aria-label={"删除第 " + (index + 1) + " 个时间"} onClick={() => edit({ times: args.times.filter((_, at) => at !== index) })}>移除</button>
              </span>)}
              {args.times.length < 4 && <button type="button" className="btn btn-ghost btn-sm" onClick={() => edit({ times: [...args.times, "09:00"] })}><Plus size={13}/>加一个时间</button>}
              {next && <small>下次 {next.day} {next.time}</small>}
            </span>{tag("times")}</div>
            <div className="agent-field"><span>重复</span><span className="agent-field-days">{weekdayLabels.map((label, day) => <button key={day} type="button" aria-label={"周" + label} aria-pressed={args.weekdays.includes(day)} onClick={() => toggleDay(day)}>{label}</button>)}</span>{tag("weekdays")}</div>
            <div className="agent-field"><span>执行位置</span><span className="agent-field-static">{plan.location} · 随机延后 0–{jitter} 分钟</span><small className={"agent-source is-" + (args.jitterMins === undefined ? "default" : "user")}>{args.jitterMins === undefined ? "默认值" : "来自你的说明"}</small></div>
          </div>
          : <dl className="agent-change-summary">
            {plan.changes.map(change => <div key={change.field}><dt>{change.label}</dt><dd>{change.before ? change.before + " → " : ""}{change.after}<small className={"agent-source is-" + change.source}>{SOURCE[change.source]}</small></dd></div>)}
            {plan.target && <div><dt>操作对象</dt><dd><button type="button" className="agent-text-button" onClick={() => onLocate(taskId)}>{plan.target}</button></dd></div>}
          </dl>}

          <div className="agent-plan-foot">
            <div className="agent-plan-notes">
              {previewError && <span role="alert">预览失败，请重新编辑或取消计划。{previewError}</span>}
              {plan.missing.length > 0 && <span><CircleAlert size={13}/>还缺：{plan.missing.join("、")}</span>}
              {plan.issues.map(issue => <span key={issue} className="is-issue"><CircleAlert size={13}/>{issue}</span>)}
              {expiresText && <small className="agent-plan-expiry"><Clock3 size={12}/>{expiresText}</small>}
              {plan.tool === "task.create" && <small>确认后任务才会进入校验和调度流程。</small>}
            </div>
            <div className="agent-inline-actions agent-plan-actions">
              <button type="button" className="btn btn-ghost btn-sm" disabled={busy || !!optimistic.current} onClick={onCancel}><RotateCcw size={13}/>{tool.cancel}</button>
              <button type="button" className="btn btn-primary btn-sm" disabled={blocked} onClick={onConfirm}><Check size={13}/>{confirmLabel}</button>
            </div>
          </div>
        </>}
  </div>;
}
