import SettingRow from "./SettingRow";
import { ChevronDown, Download, FileSearch, FileText, Info, RefreshCw } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { api } from "../../api";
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
  const toggleRef = useRef<HTMLButtonElement>(null);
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
    <>
      <h2>软件更新</h2>
      <div className="panel settings-list about-panel">
        <SettingRow name="version" icon={Info} title={"TimerBox v" + pkg.version}>
          <button
            type="button"
            className="btn btn-ghost about-toggle"
            ref={toggleRef}
            aria-expanded={open}
            aria-controls="changelog-history"
            onClick={() => setOpen((value) => !value)}
          >
            更新历史
            <ChevronDown size={14} className={open ? "about-chevron is-open" : "about-chevron"} aria-hidden="true" />
          </button>
        </SettingRow>
        {open && <div className="cl-wrap" id="changelog-history" role="region" aria-label="更新历史" tabIndex={0} ref={historyRef}
          onClick={event => {
            // 展开旧版本后按钮会卸载，保留阅读位置和键盘滚动能力。
            if ((event.target as Element).closest(".cl-more")) event.currentTarget.focus({ preventScroll: true });
          }}
          onKeyDown={event => {
            if (event.key !== "Escape") return;
            event.stopPropagation();
            setOpen(false);
            toggleRef.current?.focus();
          }}>
          <ChangelogView limit={1} />
        </div>}
        <SettingRow name="update" icon={RefreshCw} title="软件更新" hint={update.lastCheckedAt && formatCheckedAt(update.lastCheckedAt)}>
          <StatusPill update={update} />
        </SettingRow>
        <SettingRow name="preload" icon={Download} title="自动预下载更新" htmlFor="update-preload" hint="后台下载安装包，安装和重启前会请你确认。">
          <span className="switch">
            <input id="update-preload" type="checkbox" role="switch" checked={update.autoPreload}
              onChange={event => update.setAutoPreload(event.target.checked)} />
            <span className="track" />
          </span>
        </SettingRow>
      </div>
      <h2>诊断</h2>
      <div className="panel settings-list about-panel">
        <SettingRow name="diagnostics" icon={FileSearch} title="诊断日志" hint={<>导出不含账号与日志正文。
          {logPath && <code className="settings-log-path">{logPath}</code>}
          {error && <span className="is-error" role="alert">{error}</span>}
        </>}>
          <button className="btn btn-ghost btn-sm" onClick={() => {
            setError("");
            void api.exportDiagnostics().catch(e => setError("导出诊断失败，" + String(e)));
          }}>导出诊断</button>
          <button className="btn btn-ghost btn-sm" onClick={() => {
            setError("");
            void api.openLogFile().catch(e => setError("打开日志失败，" + String(e)));
          }}><FileText size={15} aria-hidden="true" />打开日志文件</button>
        </SettingRow>
      </div>
    </>
  );
}
