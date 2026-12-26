import { usePageScene } from "../../agent/pageCompanion";
import "./secondary.css";
import "./logs.css";
import { memo, useRef, useLayoutEffect, useMemo, useState } from "react";
import { CalendarClock, Check, ChevronDown, CircleAlert, Download, History, Minus, Search, SearchX, SlidersHorizontal, Trash2, X } from "lucide-react";
import { cloudLabel } from "../../planState";
import type { AppCloudDashboard, LastRun, RunRecord, TaskConfig } from "../../api";
import { exportRuns, type RunExportFormat } from "../../runExport";
import { downloadBlob } from "../../download";
import { balanceText, runVerdict, skippedStep, stepText, uncertainStep } from "../../执行明细";
import { checkinDetail, checkinTone, retryText } from "../../checkin";
import { useTwoStep } from "../../useTwoStep";
import { accountKeys, accountResults, checkinAccount } from "../../accountResults";
import Footprints from "./Footprints";
import { localDay } from "./AccountAssets";

export interface LogTarget {
  /** 从回放打开全部日志时清除旧筛选，但不展开某条明细。 */
  id: string | null;
  cloudRun?: AppCloudDashboard["runs"][number] & { taskName: string; deviceName: string };
}

interface Props {
  active: boolean;
  logs: RunRecord[];
  last: LastRun | null;
  onClear: () => void;
  tasks?: TaskConfig[];
  onViewTask?: (taskId: string) => void;
  focusRun?: LogTarget | null;
}

const filters = ["全部", "失败", "待核实"] as const;
const empty = { status: "全部", account: "", device: "", date: "", query: "" };

function runMeta(label: string, elapsed: number) {
  const text = [label, Number.isFinite(elapsed) && elapsed + " ms"].filter(Boolean).join(" · ");
  return text && <small>{text}</small>;
}

function describe(record: RunRecord, accountKey?: string) {
  if (record.system_event) {
    return {
      record, failed: record.system_event.level === "error", pending: false, source: "云端",
      status: record.system_event.level === "error" ? "云端异常" : "连接恢复", rows: [],
      summary: record.system_event.category,
    };
  }
  const { failed, pending, status, summary: totals } = runVerdict(record);
  const source = record.trigger === "云端" ? "云端" : "本机";
  const identity = checkinAccount(record);
  const rows = record.checkin ? [{ user: record.checkin.account, device: "", key: accountKey ?? identity!.key, label: identity!.label }]
    : record.results.map(row => ({ ...row, key: row.user, label: "Zepp Life · " + row.user }));
  const summary = record.checkin
    ? (!failed && !pending && balanceText(record.checkin)) || checkinDetail(record.checkin.outcome)
    : rows.length === 1 ? (!failed && !pending && stepText(record.results[0])) || record.results[0].message : totals;
  return { record, failed, pending, source, status, rows, summary };
}

function LogsView({ active, logs, last, onClear, onViewTask, tasks, focusRun }: Props) {
  const menu = useRef<HTMLDetailsElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const [filter, setFilter] = useState(empty);
  const [showReport, setShowReport] = useState(false);
  const [filtersOpen, setFiltersOpen] = useState(false);
  const items = useMemo(() => {
    const keys = accountKeys(logs);
    return logs.map(record => describe(record, keys.get(record.id))).sort((a, b) => b.record.time.localeCompare(a.record.time));
  }, [logs]);
  const accountGroups = useMemo(() => accountResults(logs, localDay()), [logs]);
  const accounts = new Map<string, string>();
  const devices = new Set<string>(filter.device ? [filter.device] : []);
  const query = filter.query.trim().toLowerCase();
  const hasFilters = filter.status !== "全部" || Boolean(filter.account || filter.device || filter.date || filter.query);
  const activeCount = (filter.account ? 1 : 0) + (filter.device ? 1 : 0) + (filter.date ? 1 : 0);
  for (const { source, rows } of items) {
    devices.add(source);
    for (const row of rows) {
      if (row.user || row.key) accounts.set(row.key, accountGroups.find(group => group.key === row.key)?.label ?? row.label);
      if (row.device) devices.add(row.device);
    }
  }
  const matchesFor = (status: string) => items.filter(({ record, failed, pending, source, rows }) => {
    if ((status === "失败" && !failed) || (status === "待核实" && !pending)) return false;
    if (!record.time.startsWith(filter.date)) return false;
    const named = (record.task_name || "刷步").toLowerCase().includes(query)
      || record.task_id.toLowerCase().includes(query)
      || (record.system_event?.category ?? "").toLowerCase().includes(query)
      || (record.system_event?.detail ?? "").toLowerCase().includes(query);
    const byDevice = filter.device && filter.device !== source;
    if (named && !filter.account && !byDevice) return true;
    return rows.some((row, index) => {
      if (!named && !row.label.toLowerCase().includes(query)) return false;
      if (filter.account && row.key !== filter.account || byDevice && row.device !== filter.device) return false;
      if (record.checkin || status === "全部") return true;
      const result = record.results[index];
      return status === "待核实" ? uncertainStep(result) : !result.success && !uncertainStep(result) && !skippedStep(result);
    });
  });
  const groups = filters.map(status => ({ status, records: matchesFor(status) }));
  const matches = groups.find(group => group.status === filter.status)!.records;
  const problem = matches.find(item => item.failed) ?? matches.find(item => item.pending);
  usePageScene(active, "logs", problem?.failed ? "failed" : problem ? "uncertain" : "logs", problem?.record.id,
    problem?.failed ? "有异常记录，可展开查看" : problem ? "有结果待核实" : undefined);
  const fallback = focusRun?.cloudRun && !hasFilters && !items.some(item => item.record.id === focusRun.id) ? focusRun.cloudRun : null;

  // 从计划定位单条日志时，先让被旧筛选隐藏的记录重新挂载。
  useLayoutEffect(() => {
    if (!focusRun) return;
    setFilter(empty);
    setShowReport(false);
    if (focusRun.id === null) return;
    const frame = requestAnimationFrame(() => {
      const target = document.getElementById("run-" + focusRun.id);
      if (target) {
        document.querySelectorAll<HTMLDetailsElement>(".log-item details[open]").forEach(el => { el.open = false; });
        const details = target.querySelector<HTMLDetailsElement>(".log-item details");
        if (details) details.open = true;
        target.focus({ preventScroll: true });
      }
      target?.scrollIntoView?.({ block: "center" });
    });
    return () => cancelAnimationFrame(frame);
  }, [focusRun]);
  /** 清空日志不可恢复：第一次点只是进入待确认，隔一小会儿的第二次才真清 */
  const [clearArmed, tapClear, cancelClear] = useTwoStep<"clear">();
  useLayoutEffect(() => {
    if (!active || focusRun) {
      menu.current?.removeAttribute("open");
      cancelClear();
    }
  }, [active, focusRun, cancelClear]);
  const clearDisabled = logs.length === 0 && !last;

  function closeMenu() {
    cancelClear();
    menu.current?.removeAttribute("open");
    menu.current?.querySelector("summary")?.focus();
  }

  function requestClear() {
    if (clearDisabled) return;
    const step = tapClear("clear");
    if (step === "confirm") {
      closeMenu();
      setExportNote(null);
      onClear();
    }
  }

  /** 导出当前筛选结果（CSV / JSON，只含脱敏展示字段） */
  const [exportNote, setExportNote] = useState<{ text: string; failed: boolean } | null>(null);
  const [exporting, setExporting] = useState<"" | RunExportFormat>("");
  function exportFiltered(format: RunExportFormat) {
    if (matches.length === 0 || exporting) return;
    closeMenu();
    setExporting(format);
    setExportNote(null);
    // 先让按钮切到「正在导出…」再序列化：日志量大时主线程会忙一小会儿，不至于看起来像没反应
    window.setTimeout(() => {
      try {
        const content = exportRuns(matches.map((m) => m.record), format);
        const blob = new Blob([format === "csv" ? "\ufeff" + content : content], {
          type: format === "csv" ? "text/csv;charset=utf-8" : "application/json;charset=utf-8",
        });
        const stamp = new Date().toISOString().slice(0, 10);
        downloadBlob(blob, `timerbox-runs-${stamp}.${format}`);
        setExportNote({ text: `已导出 ${matches.length} 条记录（${format.toUpperCase()}）`, failed: false });
      } catch (e) {
        const reason = e instanceof Error ? e.message : String(e);
        setExportNote({ text: `导出失败，${reason}。可在「导出与管理」中重试。`, failed: true });
      } finally {
        setExporting("");
      }
    }, 0);
  }

  return (
    <section className="secondary" id="view-logs" hidden={!active} aria-labelledby="logs-heading"
      onClickCapture={event => {
        // 内联操作区会改变布局。等点击命中后再收起，避免按下筛选时目标先移走。
        if (menu.current?.open && !menu.current.contains(event.target as Node)) {
          menu.current.open = false;
          cancelClear();
        }
      }}>
      <div className="page-head">
        <div className="secondary-line">
          <h1 className="workspace-title" id="logs-heading">执行日志</h1>
          {logs.length > 0 && <button className="btn btn-ghost btn-sm" aria-expanded={showReport} onClick={() => setShowReport(!showReport)}>{showReport ? "收起足迹" : "我的足迹"}</button>}
        </div>
        {!clearDisabled && <details className="workspace-export" ref={menu}
          onToggle={e => { if (!e.currentTarget.open) cancelClear(); }}
          onBlur={e => { if (!e.currentTarget.contains(e.relatedTarget)) cancelClear(); }}
          onKeyDown={e => {
            if (e.key === "Escape" && e.currentTarget.open) {
              e.preventDefault();
              e.stopPropagation();
              closeMenu();
            }
          }}>
          <summary className="btn btn-ghost"><Download size={15} aria-hidden="true" />导出与管理<ChevronDown size={14} aria-hidden="true" /></summary>
          <div>
            <button
              className="btn btn-ghost"
              type="button"
              onClick={() => exportFiltered("csv")}
              disabled={matches.length === 0 || !!exporting}
              title="导出当前筛选结果为 CSV（不含凭据等敏感字段）"
            >
              <Download size={16} aria-hidden="true" />{exporting === "csv" ? "正在导出…" : "导出 CSV"}
            </button>
            <button
              className="btn btn-ghost"
              type="button"
              onClick={() => exportFiltered("json")}
              disabled={matches.length === 0 || !!exporting}
              title="导出当前筛选结果为 JSON（不含凭据等敏感字段）"
            >
              <Download size={16} aria-hidden="true" />{exporting === "json" ? "正在导出…" : "导出 JSON"}
            </button>
            <button
              className={clearArmed ? "log-clear btn btn-danger" : "log-clear btn btn-ghost"}
              type="button"
              onClick={requestClear}
              disabled={clearDisabled}
              title={clearArmed ? "再点一次以清空全部执行日志（不可恢复）" : "清空执行日志（会先要求确认）"}
            >
              <Trash2 size={16} aria-hidden="true" />{clearArmed ? "确认清空" : "清空日志"}
            </button>
            {clearArmed && <p className="secondary-alert" role="alert">将永久清空全部执行日志，包括筛选外的记录。按 Esc 可取消。</p>}
          </div>
        </details>}
      </div>
      {exporting && <p className="log-export-note" role="status">正在导出 {exporting.toUpperCase()}…</p>}
      {exportNote && <div className="log-export-note" role={exportNote.failed ? "alert" : "status"}>
        {exportNote.failed ? <CircleAlert size={16} aria-hidden="true" /> : <Check size={16} aria-hidden="true" />}
        <span>{exportNote.text}</span>
        <button className="icon-btn" aria-label="关闭导出提示" onClick={() => { setExportNote(null); menu.current?.querySelector("summary")?.focus(); }}><X size={14} aria-hidden="true" /></button>
      </div>}
      {active && logs.length > 0 && showReport && <Footprints logs={logs} />}
      {fallback && <article id={"run-" + focusRun!.id} tabIndex={-1} className="panel workspace-issue">
        <div><strong>{fallback.taskName} · 云端回执 · {fallback.outcome_label || cloudLabel(fallback.outcome)}</strong>
          <p>{new Date(fallback.created_at * 1000).toLocaleString()} · {fallback.deviceName}{fallback.account && " · " + fallback.account}</p>
          <p>{fallback.detail}</p>
          <details><summary>来源详情</summary>任务编号 {fallback.task_local_id}</details><small>本机暂无对应日志，此回执来自云端，不计入本机导出。</small>
        </div>
      </article>}
      {(logs.length > 0 || hasFilters) && <div className="workspace-logs-filter task-filter" role="group" aria-label="执行结果">
        {groups.map(({ status, records }) => <button key={status} aria-pressed={filter.status === status}
          onClick={() => setFilter({ ...filter, status })}>{status} <small>{records.length}</small></button>)}
      </div>}
      {(logs.length > 0 || hasFilters) && <div className="log-filters">
        <div className="log-search-row">
          <label className="task-search">
            <Search size={15} aria-hidden="true" />
            <input ref={search} type="search" aria-label="搜索日志任务或账号" placeholder="搜索任务或账号" value={filter.query} onChange={e => setFilter({ ...filter, query: e.target.value })} />
          </label>
          <button
            type="button"
            className="btn btn-ghost filter-toggle"
            aria-expanded={filtersOpen}
            aria-controls="log-filter-panel"
            onClick={() => setFiltersOpen((open) => !open)}
          >
            <SlidersHorizontal size={14} aria-hidden="true" />
            筛选
            {activeCount > 0 && <span className="filter-count" aria-label={`${activeCount} 项已选`}>{activeCount}</span>}
          </button>
          {hasFilters && <button className="btn btn-ghost btn-sm" onClick={() => { setFilter(empty); search.current?.focus(); }}>清除筛选</button>}
        </div>
        {(activeCount > 0) && <div className="filter-chips" role="group" aria-label="已选筛选条件">
          {filter.account && (
            <button type="button" className="filter-chip" aria-label="移除筛选 账号"
              onClick={() => setFilter({ ...filter, account: "" })}>
              账号：{accounts.get(filter.account) || filter.account}<X size={13} aria-hidden="true" />
            </button>
          )}
          {filter.device && (
            <button type="button" className="filter-chip" aria-label="移除筛选 设备"
              onClick={() => setFilter({ ...filter, device: "" })}>
              设备：{filter.device}<X size={13} aria-hidden="true" />
            </button>
          )}
          {filter.date && (
            <button type="button" className="filter-chip" aria-label="移除筛选 日期"
              onClick={() => setFilter({ ...filter, date: "" })}>
              日期：{filter.date}<X size={13} aria-hidden="true" />
            </button>
          )}
        </div>}
        {filtersOpen && <div className="log-filter-panel" id="log-filter-panel">
          <div className="log-filter-fields">
            <select aria-label="筛选账号" value={filter.account} onChange={e => setFilter({ ...filter, account: e.target.value })}>
              <option value="">全部账号</option>
              {[...accounts].map(([key, label]) => <option key={key} value={key}>{label}</option>)}
            </select>
            <select aria-label="筛选设备" value={filter.device} onChange={e => setFilter({ ...filter, device: e.target.value })}>
              <option value="">全部设备</option>
              {[...devices].map(d => <option key={d}>{d}</option>)}
            </select>
            <input type="date" aria-label="执行日期" value={filter.date} onChange={e => setFilter({ ...filter, date: e.target.value })} />
          </div>
        </div>}
      </div>}
      <div className="panel log-list">
        {logs.length > 0 && !matches.length && <div className="empty" role="status">
          <SearchX size={24} aria-hidden="true" />
          <strong>没有匹配的记录</strong>
          <span>请更换关键词或清除筛选，查看全部 {logs.length} 条记录。</span>
        </div>}
        {logs.length === 0 && !fallback && (
          <div className="empty" role="status">
            <History size={24} aria-hidden="true" />
            <strong>还没有执行记录</strong>
            <span>任务执行后，可以在这里查看结果、排查异常或导出记录。</span>
          </div>
        )}
        {matches.map(({ record, status, source, pending, failed, summary, rows }) => {
          const checkin = record.checkin ?? null;
          // 余额与限流提示：这次读到了才出现，没有就不占地方
          const note = checkin
            ? [balanceText(checkin, true), retryText(checkin)].filter(Boolean).join(" · ")
            : "";
          const tone = failed ? "is-error" : pending ? "warn" : checkin ? checkinTone(checkin.outcome) : record.success || record.system_event?.level === "info" ? "ok" : "muted";
          const Icon = failed || pending ? CircleAlert : tone === "ok" ? Check : Minus;
          const taskExists = record.task_id && (!tasks || tasks.some(t => t.id === record.task_id));
          const iconLabel = tone === "ok" ? "成功" : failed || pending ? "需要处理" : "无需处理";
          return (
            <article className="log-item" id={"run-" + record.id} tabIndex={-1} key={record.id}
              onFocus={event => {
                if (event.target === event.currentTarget) event.currentTarget.querySelector("details")!.open = true;
              }}>
              {onViewTask && taskExists && <button className={failed || pending ? "log-jump needs-action" : "log-jump"}
                title="回到计划" aria-label={"回到计划 " + record.task_name} onClick={() => onViewTask(record.task_id)}>
                {failed || pending ? "回到计划" : <CalendarClock size={16} aria-hidden="true" />}
              </button>}
              <details>
                <summary className="log-overview" title={record.system_event ? "问题详情" : "执行明细"}>
                  <span className={"secondary-badge " + tone}><Icon size={14} aria-hidden="true" />{status}</span>
                  <strong>{record.task_name || "刷步"}</strong>
                  <span className={"log-result " + (failed ? "is-error" : "")}>{summary}</span>
                  <small>{record.time} · {source}{source !== record.trigger && " · " + record.trigger}{rows.length === 1 && record.task_name !== (accounts.get(rows[0].key) || rows[0].label) && " · " + (accounts.get(rows[0].key) || rows[0].label)}</small>
                  <ChevronDown className="log-arrow" size={16} aria-hidden="true" />
                </summary>
                <div className="log-detail-title">{record.system_event ? "问题详情" : "执行明细"}{!checkin && !record.system_event && " · " + record.success + "/" + record.results.length + " 个账号成功"}</div>
                {record.system_event ? (
                  <div className="log-row">
                    {record.system_event.level === "error" ? <CircleAlert size={15} className="is-error" aria-label="云端异常" /> : <Check size={15} className="ok" aria-label="连接恢复" />}
                    <span className="log-user">{record.system_event.category}</span>
                    <span className="log-msg">{record.system_event.detail}<small>云端系统事件</small></span>
                    <span />
                  </div>
                ) : checkin ? (
                  <div className="log-row">
                    <Icon size={15} className={tone} aria-label={iconLabel} />
                    <span className="log-user">{accounts.get(rows[0].key) || rows[0].label}</span>
                    <span className="log-msg">
                      {note && <span className="log-note">{note}</span>}
                      {checkinDetail(checkin.outcome)}
                      {runMeta(checkin.business_day, checkin.elapsed_ms)}
                    </span>
                    <span />
                  </div>
                ) : (
                  record.results.map((result, index) => (
                    <div className="log-row" key={index}>
                      {result.success ? <Check size={15} className="ok" aria-label="成功" /> : skippedStep(result) ? <Minus size={15} aria-label="已跳过" /> : <CircleAlert size={15} className={uncertainStep(result) ? "warn" : "is-error"} aria-label={uncertainStep(result) ? "待核实" : "失败"} />}
                      <span className="log-user">{result.user}</span>
                      <span className="log-msg">
                        {!uncertainStep(result) && !skippedStep(result) && <span className="log-note">{stepText(result, true)}</span>}
                        {result.message}
                        {runMeta(result.device, result.elapsed_ms)}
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
