import { useEffect, useRef, useState } from "react";
import { api } from "../../api";
import { ChevronDown, FileText } from "lucide-react";
import ChangelogView from "../../ChangelogView";
import StatusPill from "../../update/StatusPill";
import { formatCheckedAt } from "../../update/progress";
import type { UpdateController } from "../../useUpdate";
import pkg from "../../../package.json";

interface Props {
  /**
   * 递增信号：导航上的未读点被点过之后，自动展开并滚到这里。
   * 用信号而不是布尔值，是为了「已经在设置页、再点一次红点」也能响应。
   */
  focusSignal: number;
  update: UpdateController;
}

/**
 * 设置页最底下的「关于」。
 *
 * 版本号直接读 package.json：三处版本由 scripts/sync-version.mjs 保证一致，
 * 再引一个注入变量只会多一处能对不上的地方。
 */
export default function SettingsAbout({ focusSignal, update }: Props) {
  const [error, setError] = useState("");
  const [logPath, setLogPath] = useState("");
  const [open, setOpen] = useState(false);
  const historyRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    let alive = true;
    void api.getLogPath().then((path) => { if (alive) setLogPath(path); }).catch(() => {});
    return () => { alive = false; };
  }, []);
  useEffect(() => {
    if (!focusSignal) return;
    setOpen(true);
    // 展开要到下一次渲染才存在，等一帧再滚，否则 ref 还是 null
    const frame = requestAnimationFrame(() => {
      historyRef.current?.focus({ preventScroll: true });
      historyRef.current?.scrollIntoView?.({ block: "start" });
    });
    return () => cancelAnimationFrame(frame);
  }, [focusSignal]);

  return (
    <div className="panel settings-list about-panel" aria-labelledby="about-heading">
      <div className="setting-row" data-setting="version">
        <div>
          <label id="about-heading">关于</label>
          <p>
            TimerBox v{pkg.version} · 任务按时间表执行，电脑关着也能交给云端代跑。
          </p>
        </div>
        <button
          type="button"
          className="btn btn-ghost about-toggle"
          aria-expanded={open}
          aria-controls="changelog-history"
          onClick={() => setOpen((value) => !value)}
        >
          更新历史
          <ChevronDown size={14} className={open ? "about-chevron is-open" : "about-chevron"} aria-hidden="true" />
        </button>
      </div>

      <div className="setting-row" data-setting="update">
        <div><strong>软件更新</strong>{update.lastCheckedAt && <p>{formatCheckedAt(update.lastCheckedAt)}</p>}</div>
        <StatusPill update={update} />
      </div>
      <div className="setting-row" data-setting="preload">
        <div><label htmlFor="update-preload">自动预下载更新</label>
          <p>使用网络和磁盘在后台下载并校验安装包，安装和重启前会请你确认。</p></div>
        <span className="switch">
          <input id="update-preload" type="checkbox" role="switch" checked={update.autoPreload}
            onChange={event => update.setAutoPreload(event.target.checked)} />
          <span className="track" />
        </span>
      </div>
      <div className="setting-row" data-setting="diagnostics">
        <div><strong>诊断日志</strong><p>导出仅含版本、平台、错误统计和界面异常时间，不含账号与日志正文。</p>
          {logPath && <p>日志文件：<code>{logPath}</code></p>}
          {error && <p className="is-error" role="alert">{error}</p>}
        </div>
        <div className="secondary-line">
        <button className="btn btn-ghost btn-sm" onClick={() => {
          setError("");
          void api.exportDiagnostics().catch(e => setError("导出诊断失败，" + String(e)));
        }}>导出诊断</button>
        <button className="btn btn-ghost btn-sm" onClick={() => {
          setError("");
          void api.openLogFile().catch(e => setError("打开日志失败，" + String(e)));
        }}><FileText size={15} aria-hidden="true" />打开日志文件</button>
        </div>
      </div>
      {open ? (
        <div className="cl-wrap" tabIndex={-1} ref={historyRef}>
          <ChangelogView id="changelog-history" />
        </div>
      ) : null}
    </div>
  );
}
