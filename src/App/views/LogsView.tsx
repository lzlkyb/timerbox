import "./secondary.css";
import { memo, useLayoutEffect, useMemo, useState } from "react";
import { Check, CircleAlert, History, Minus, Trash2 } from "lucide-react";
import type { AccountResult, LastRun, RunRecord, TaskConfig } from "../../api";
import { balanceText, stepText } from "../../执行明细";
import { checkinDetail, checkinLabel, checkinTone, retryText } from "../../checkin";
import { useTwoStep } from "../../useTwoStep";

interface Props {
  active: boolean;
  logs: RunRecord[];
  last: LastRun | null;
  onClear: () => void;
  tasks?: TaskConfig[];
  onViewTask?: (taskId: string) => void;
  focusRun?: { id: string } | null;
}

const filters = ["全部", "失败", "待核实"] as const;
const empty = { status: "全部", account: "", device: "", date: "", query: "" };

// 旧的云端刷步日志将 uncertain 也记入 failed，只有回执文本能与普通失败区分。
function uncertain(row: AccountResult) {
  return !row.success && row.message.startsWith("结果待核实");
}

function describe(record: RunRecord) {
  const outcome = record.checkin?.outcome;
  const uncertainCount = record.results.filter(uncertain).length;
  const pending = outcome ? ["needs-verification", "unconfirmed"].includes(outcome.code)
    : uncertainCount > 0;
  const failed = outcome ? !pending && checkinTone(outcome) === "warn" : record.failed > uncertainCount;
  const status = outcome ? checkinLabel(outcome) : failed ? record.success ? "部分失败" : "失败"
    : pending ? "已提交，待核实" : record.success ? "成功" : "无结果";
  const source = record.trigger === "云端" ? "云端" : "本机";
  const rows = record.checkin ? [{ user: record.checkin.account, device: "" }] : record.results;
  const summary = record.checkin ? balanceText(record.checkin) || checkinDetail(record.checkin.outcome)
    : rows.length === 1 ? pending ? record.results[0].message : stepText(record.results[0]) || record.results[0].message
    : "成功 " + record.success + " · 失败 " + (record.failed - uncertainCount) + (pending ? " · 待核实 " + uncertainCount : "");
  return { record, failed, pending, source, status, rows, summary };
}

function LogsView({ active, logs, last, onClear, onViewTask, tasks, focusRun }: Props) {
  const [filter, setFilter] = useState(empty);
  const items = useMemo(() => logs.map(describe).sort((a, b) => b.record.time.localeCompare(a.record.time)), [logs]);
  const accounts = new Set<string>(filter.account ? [filter.account] : []);
  const devices = new Set<string>(filter.device ? [filter.device] : []);
  const query = filter.query.trim().toLowerCase();
  for (const { source, rows } of items) {
    devices.add(source);
    for (const row of rows) {
      if (row.user) accounts.add(row.user);
      if (row.device) devices.add(row.device);
    }
  }
  const matches = items.filter(({ record, failed, pending, source, rows }) => {
    if ((filter.status === "失败" && !failed) || (filter.status === "待核实" && !pending)) return false;
    if (!record.time.startsWith(filter.date) || !(record.task_name || "刷步").toLowerCase().includes(query)) return false;
    const byDevice = filter.device && filter.device !== source;
    if (!filter.account && !byDevice) return true;
    return rows.some((row, index) => {
      if (filter.account && row.user !== filter.account || byDevice && row.device !== filter.device) return false;
      if (record.checkin || filter.status === "全部") return true;
      const result = record.results[index];
      return filter.status === "待核实" ? uncertain(result) : !result.success && !uncertain(result);
    });
  });

  // 从计划定位单条日志时，先让被旧筛选隐藏的记录重新挂载。
  useLayoutEffect(() => {
    if (!focusRun) return;
    setFilter(empty);
    const frame = requestAnimationFrame(() => {
      const target = document.getElementById("run-" + focusRun.id);
      target?.focus({ preventScroll: true });
      target?.scrollIntoView?.({ block: "center" });
    });
    return () => cancelAnimationFrame(frame);
  }, [focusRun]);
  /** 清空日志不可恢复：第一次点只是进入待确认，隔一小会儿的第二次才真清 */
  const [clearArmed, tapClear] = useTwoStep<"clear">();
  const clearDisabled = logs.length === 0 && !last;

  function requestClear() {
    if (clearDisabled) return;
    const step = tapClear("clear");
    if (step === "confirm") onClear();
  }

  return (
    <section className="secondary" id="view-logs" hidden={!active} aria-labelledby="logs-heading">
      <div className="page-head">
        <div className="secondary-line"><h1 id="logs-heading">执行日志</h1><small role="status">{matches.length} / {logs.length} 条</small></div>
        {clearArmed ? (
          <button
            className="btn btn-danger"
            onClick={requestClear}
            disabled={clearDisabled}
            title="再点一次以清空全部执行日志（不可恢复）"
          >
            <Trash2 size={16} aria-hidden="true" />确认清空
          </button>
        ) : (
          <button
            className="btn btn-ghost"
            onClick={requestClear}
            disabled={clearDisabled}
            title="清空执行日志（会先要求确认）"
          >
            <Trash2 size={16} aria-hidden="true" />清空日志
          </button>
        )}
      </div>
      {clearArmed && <p className="secondary-alert" role="alert">将永久清空全部执行日志，包括筛选外的记录。</p>}
      {(logs.length > 0 || filter !== empty) && <div className="log-filters">
        <div className="secondary-options" role="group" aria-label="执行结果">
          {filters.map(status => <button key={status} aria-pressed={filter.status === status} onClick={() => setFilter({ ...filter, status })}>
            {status} {status === "全部" ? items.length : items.filter(i => status === "失败" ? i.failed : i.pending).length}
          </button>)}
        </div>
        <input type="search" aria-label="搜索日志任务" placeholder="搜索任务" value={filter.query} onChange={e => setFilter({ ...filter, query: e.target.value })} />
        <select aria-label="筛选账号" value={filter.account} onChange={e => setFilter({ ...filter, account: e.target.value })}>
          <option value="">全部账号</option>
          {[...accounts].map(a => <option key={a}>{a}</option>)}
        </select>
        <select aria-label="筛选设备" value={filter.device} onChange={e => setFilter({ ...filter, device: e.target.value })}>
          <option value="">全部设备</option>
          {[...devices].map(d => <option key={d}>{d}</option>)}
        </select>
        <input type="date" aria-label="执行日期" value={filter.date} onChange={e => setFilter({ ...filter, date: e.target.value })} />
        <button className="btn btn-ghost btn-sm" disabled={filter === empty} onClick={() => setFilter(empty)}>清除筛选</button>
      </div>}
      <div className="panel log-list">
        {logs.length > 0 && !matches.length && <div className="empty"><strong>没有匹配的记录</strong><span>请修改或清除筛选条件。</span></div>}
        {logs.length === 0 && (
          <div className="empty">
            <History size={24} aria-hidden="true" />
            <strong>还没有执行记录</strong>
            <span>任务执行后，结果会显示在这里。</span>
          </div>
        )}
        {matches.map(({ record, status, source, pending, failed, summary, rows }) => {
          const checkin = record.checkin ?? null;
          // 余额与限流提示：这次读到了才出现，没有就不占地方
          const note = checkin
            ? [balanceText(checkin, true), retryText(checkin)].filter(Boolean).join(" · ")
            : "";
          const tone = failed ? "is-error" : pending ? "warn" : checkin ? checkinTone(checkin.outcome) : record.success ? "ok" : "muted";
          const Icon = failed || pending ? CircleAlert : tone === "ok" ? Check : Minus;
          const taskExists = record.task_id && (!tasks || tasks.some(t => t.id === record.task_id));
          const iconLabel = tone === "ok" ? "成功" : failed || pending ? "需要处理" : "无需处理";
          return (
            <article className="log-item" id={"run-" + record.id} tabIndex={-1} key={record.id}
              onFocus={event => {
                if (event.target === event.currentTarget) event.currentTarget.querySelector("details")!.open = true;
              }}>
              <header className="log-overview">
                <div>
                  <div className="secondary-line">
                    <span className={"secondary-badge " + tone}><Icon size={14} aria-hidden="true" />{status}</span>
                    <h2>{record.task_name || "刷步"}</h2>
                  </div>
                  <small>{source === "本机" && "本机 · "}{record.trigger} · {record.time}{rows.length === 1 && rows[0].user && " · " + rows[0].user}</small>
                </div>
                <div>{summary}</div>
                {onViewTask && taskExists && <button className="btn btn-ghost btn-sm" onClick={() => onViewTask(record.task_id)}>回到计划</button>}
              </header>
              <details>
                <summary>执行明细{!checkin && " · " + record.success + "/" + record.results.length + " 个账号成功"}</summary>
                {checkin ? (
                  <div className="log-row">
                    <Icon size={15} className={tone} aria-label={iconLabel} />
                    <span className="log-user">{checkin.site}</span>
                    <span className="log-msg">
                      {note && <span className="log-note">{note}</span>}
                      {checkinDetail(checkin.outcome)}
                      <small>{checkin.business_day} · {checkin.elapsed_ms} ms</small>
                    </span>
                    <span />
                  </div>
                ) : (
                  record.results.map((result, index) => (
                    <div className="log-row" key={index}>
                      {result.success ? <Check size={15} className="ok" aria-label="成功" /> : <CircleAlert size={15} className={uncertain(result) ? "warn" : "is-error"} aria-label={uncertain(result) ? "待核实" : "失败"} />}
                      <span className="log-user">{result.user}</span>
                      <span className="log-msg">
                        {!uncertain(result) && <span className="log-note">{stepText(result, true)}</span>}
                        {result.message}
                        <small>{result.device && result.device + " · "}{result.elapsed_ms} ms</small>
                      </span>
                      {result.from_cache && <span className="tag">缓存</span>}
                    </div>
                  ))
                )}
              </details>
            </article>
          );
        })}
      </div>
    </section>
  );
}

// 日志列表可能很长，而父组件会因为 toast、更新时间等无关状态重渲：
// props 没变（logs 数组引用、active、onClear）就跳过。
export default memo(LogsView);
