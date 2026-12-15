import { memo } from "react";
import { Check, CircleAlert, History, Minus, Trash2 } from "lucide-react";
import type { LastRun, RunRecord } from "../../api";
import { balanceText, checkinDetail, checkinLabel, checkinTone, retryText } from "../../checkin";
import { useTwoStep } from "../../useTwoStep";

interface Props {
  active: boolean;
  logs: RunRecord[];
  last: LastRun | null;
  onClear: () => void;
}

/** 执行日志：一条记录一张卡，签到记录没有逐账号的结果列表，结论都在 checkin 里 */
function LogsView({ active, logs, last, onClear }: Props) {
  /** 清空日志不可恢复：第一次点只是进入待确认，隔一小会儿的第二次才真清 */
  const [clearArmed, tapClear] = useTwoStep<"clear">();
  const clearDisabled = logs.length === 0 && !last;

  function requestClear() {
    if (clearDisabled) return;
    const step = tapClear("clear");
    if (step === "confirm") onClear();
  }

  return (
    <section id="view-logs" hidden={!active} aria-labelledby="logs-heading">
      <div className="page-head">
        <h1 id="logs-heading">执行日志</h1>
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
      <div className="panel log-list">
        {logs.length === 0 && (
          <div className="empty">
            <History size={24} aria-hidden="true" />
            <strong>还没有执行记录</strong>
            <span>任务执行后，结果会显示在这里。</span>
          </div>
        )}
        {logs.map((record) => {
          const checkin = record.checkin ?? null;
          // 余额与限流提示：这次读到了才出现，没有就不占地方
          const note = checkin
            ? [balanceText(checkin), retryText(checkin)].filter(Boolean).join(" · ")
            : "";
          const tone = checkin ? checkinTone(checkin.outcome) : record.failed === 0 ? "ok" : "warn";
          const iconLabel = tone === "ok" ? "成功" : tone === "warn" ? "需要处理" : "无需处理";
          return (
            <article className="log-item" key={record.id}>
              <header className="log-head">
                <span className={`log-status ${tone}`}>
                  {checkin
                    ? checkinLabel(checkin.outcome)
                    : record.failed === 0
                      ? "成功"
                      : record.success === 0
                        ? "失败"
                        : "部分失败"}
                </span>
                <h2>{record.task_name || "刷步"}</h2>
                <span className="muted">{record.trigger} · {record.time}</span>
                {checkin ? (
                  <span className="log-user">{checkin.account}</span>
                ) : (
                  <span className="log-count" title="成功账号数 / 总账号数">
                    {record.success}/{record.results.length}
                  </span>
                )}
              </header>
              {checkin ? (
                <div className="log-row">
                  {tone === "ok" ? (
                    <Check size={15} className="ok" aria-label={iconLabel} />
                  ) : tone === "warn" ? (
                    <CircleAlert size={15} className="warn" aria-label={iconLabel} />
                  ) : (
                    <Minus size={15} className="muted" aria-label={iconLabel} />
                  )}
                  <span className="log-user">{checkin.site}</span>
                  <span className="log-msg">
                    {checkinDetail(checkin.outcome)}
                    {note && <span className="log-note"> · {note}</span>}
                  </span>
                  <span />
                </div>
              ) : (
                record.results.map((result, index) => (
                  <div className="log-row" key={index}>
                    {result.success ? <Check size={15} className="ok" aria-label="成功" /> : <CircleAlert size={15} className="warn" aria-label="失败" />}
                    <span className="log-user">{result.user}</span>
                    <span className="log-msg">{result.message}</span>
                    {result.from_cache && <span className="tag">缓存</span>}
                  </div>
                ))
              )}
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
