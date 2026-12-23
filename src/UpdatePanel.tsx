import { useEffect, useMemo, useRef, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { ArrowUpCircle, ArrowUpRight, CircleCheck, CircleAlert, RefreshCw, Download, X } from "lucide-react";
import { progressPercent, updateErrorHint, type UpdateState } from "./api";
import pkg from "../package.json";
import ReleaseNotes from "./ReleaseNotes";
import { noteCount } from "./UpdateNotes";
import type { UpdateController } from "./useUpdate";
import { useUpdateRestartSafety } from "./useUpdateRestartSafety";
import ActivityHint, { needsForce } from "./update/ActivityHint";
import UpdateProgress from "./update/UpdateProgress";
import { formatCheckedAt, humanSize } from "./update/progress";
import { useModalFocus } from "./useModalFocus";

const RELEASES_URL = "https://github.com/lzlkyb/timerbox/releases/latest";
const versionText = (value: string) => "v" + value.replace(/^v/i, "");

function VersionCover({ current, target }: { current: string; target?: string }) {
  const version = versionText(target || current);
  return (
    <aside className="update-brand" aria-label="版本信息">
      <b>TimerBox</b>
      <div className="update-dial" aria-hidden="true">
        <svg viewBox="0 0 266 266" fill="none" stroke="currentColor">
          <circle cx="133" cy="133" r="125" />
          <circle cx="133" cy="133" r="100" />
          <circle cx="133" cy="133" r="77" strokeWidth="7" strokeDasharray="1.1 6.963" />
          <path d="M133 33A100 100 0 0 1 233 133" strokeWidth="3" />
          <circle cx="133" cy="33" r="4" fill="currentColor" />
          <circle cx="233" cy="133" r="5" fill="var(--accent-ink)" />
          <circle cx="53" cy="193" r="5" fill="currentColor" />
        </svg>
        <img src={import.meta.env.BASE_URL + "timerbox.svg"} alt="" />
      </div>
      <div className="update-version">
        <span>{target ? "从 " + versionText(current) + " 升级至" : "当前版本"}</span>
        <strong data-long={version.length > 8 || undefined}>{version}</strong>
        <p>个人自动化工具</p>
      </div>
    </aside>
  );
}

function statusTitle(state: UpdateState, forced: boolean) {
  if (state.phase === "ready") return state.error ? "更新已安装，请重启" : "正在重启软件";
  if (state.phase === "verifying") return "正在校验安装包";
  if (state.phase === "installing") return "正在安装更新";
  if (state.phase === "downloading") {
    return state.total > 0 && state.downloaded >= state.total ? "正在校验安装包" : "正在下载更新";
  }
  if (state.phase === "staged") return "更新已就绪";
  if (forced && state.phase !== "error") return "需要更新后才能继续使用";
  if (state.phase === "checking") return "正在检查更新";
  if (state.phase === "available") return "发现新版本";
  if (state.phase === "error" && state.errorKind !== "up-to-date") {
    if (state.errorKind === "install") return "安装未完成";
    if (state.errorKind === "signature") return "安装包校验失败";
    if (state.errorSource === "check" || state.errorKind === "stale") return "更新检查失败";
    return state.info || state.errorSource === "download" ? "下载未完成" : "更新检查失败";
  }
  return "当前已是最新版本";
}

export default function UpdatePanel({ update }: { update: UpdateController }) {
  const { state, busy, busyLabel, busyTask, speed, sourceIndex, policy, lastCheckedAt,
    openSignal, check, download, install, cancel, dismiss, refreshPolicy, quitApp } = update;
  const { phase, info } = state;
  const [open, setOpen] = useState(false);
  useEffect(() => {
    if (openSignal) setOpen(true);
  }, [openSignal]);

  const forced = policy !== null;
  const ready = phase === "ready";
  const installing = phase === "installing" || (ready && !state.error);
  const downloading = phase === "downloading" || phase === "verifying";
  const retryInstall = phase === "error" && state.errorKind === "install";
  const staged = phase === "staged" || retryInstall || (ready && !installing);
  const visible = open || forced || installing || ready;
  const blocked = forced || installing || ready;
  const current = policy?.currentVersion || info?.currentVersion || pkg.version;
  const upToDate = phase === "error" && state.errorKind === "up-to-date";
  const failed = phase === "error" && !upToDate;
  const compact = !forced && (phase === "idle" || phase === "checking" || upToDate);
  const { prompted, markPrompted } = update;
  const [waiting, setWaiting] = useState(false);
  const [linkFailed, setLinkFailed] = useState(false);
  const version = info?.version;
  const remind = !forced && !!version && (waiting || (!update.isDismissed(version) && prompted !== version)) &&
    (phase === "staged" || (!update.autoPreload && phase === "available") || (waiting && retryInstall));
  const { safety, refresh } = useUpdateRestartSafety((visible && staged) || remind);
  const conflict = staged && needsForce(safety, busyTask);
  const confirmed = !busyTask && safety.state === "known" ? safety.activity.id : undefined;
  const rejectedAt = useRef(safety);
  useEffect(() => {
    // 被拒绝后必须重新读取任务标识，不能把旧任务的确认套在刚开始的任务上。
    if (busyTask) {
      rejectedAt.current = safety;
      void refresh();
    }
  }, [busyTask, refresh]);
  useEffect(() => {
    if (busyTask && rejectedAt.current !== safety && safety.state === "known") dismiss();
  }, [safety, busyTask, dismiss]);
  useEffect(() => {
    if (!remind || visible || !version || safety.state !== "known" || safety.activity.state !== "idle") return;
    if (document.hidden || document.querySelector('[role="dialog"], [role="alertdialog"]')) return;
    markPrompted(version);
    setWaiting(false);
    setOpen(true);
  }, [remind, visible, version, safety, markPrompted]);
  const card = useRef<HTMLDivElement>(null);
  const wait = useRef<HTMLButtonElement>(null);
  const close = () => {
    if (version) markPrompted(version);
    setWaiting(false);
    dismiss();
    setOpen(false);
  };
  useModalFocus(card, close, blocked, visible);
  useEffect(() => {
    if (visible && conflict) wait.current?.focus();
  }, [visible, conflict]);

  const count = useMemo(() => noteCount(info?.body), [info?.body]);
  const date = info?.date?.slice(0, 10);
  const metadata = [date && date + " 发布", count > 0 && count + " 条更新"].filter(Boolean).join("　·　");
  const openReleasePage = () => { void openUrl(RELEASES_URL).catch(() => setLinkFailed(true)); };
  const retryDownload = state.errorKind !== "stale" && state.errorSource === "download";
  const percent = progressPercent(state);
  const title = phase === "idle" && !forced && !lastCheckedAt ? "软件更新" : statusTitle(state, forced);

  const badge = phase === "available" ? "有新版本 " + version : phase === "staged" ? "已就绪 v" + version
    : phase === "downloading" && percent !== null ? "下载中 " + percent + "%" : busy ? busyLabel
    : upToDate ? "已是最新" : failed || ready ? title : "软件更新";
  const stateClass = staged ? "ready" : downloading ? "downloading" : failed ? "failed" : phase;
  const BadgeIcon = staged || upToDate ? CircleCheck : failed ? CircleAlert : busy ? RefreshCw : phase === "available" ? Download : ArrowUpCircle;
  const detail = staged ? "重启后完成更新" : downloading ? "安装包下载中" : failed ? "点击查看详情" : "TimerBox " + versionText(current);
  const action = staged ? "重启" : downloading && percent !== null ? percent + "%" : phase === "available" ? "更新" : failed || busy ? "查看" : "检查";
  return (
    <>
      {/* 保留触发按钮的 DOM，关闭弹框后焦点才能回到原处。 */}
      <button className={"update-badge sidebar-update-badge update-slot update-slot-" + stateClass} data-phase={phase}
        title={badge + " · " + formatCheckedAt(lastCheckedAt)} aria-label={badge}
        aria-haspopup="dialog" aria-expanded={visible} tabIndex={visible ? -1 : 0}
        onClick={() => { setOpen(true); if (phase === "idle") check(); }}>
        <span className="update-slot-icon"><BadgeIcon size={15} aria-hidden="true" /></span>
        <span className="sidebar-update-copy"><strong>{badge}</strong><small>{detail}</small></span>
        <span className="sidebar-update-value">{action}</span>
      </button>
      {visible && (
        <div className={blocked ? "update-gate" : "update-overlay"}
          onClick={e => { if (!blocked && e.target === e.currentTarget) close(); }}>
          <div className="update-card" ref={card} data-compact={compact || undefined}
            role="dialog" aria-modal="true" aria-labelledby="update-title" tabIndex={-1}>
            {!compact && <VersionCover current={current} target={info?.version} />}
            <div className="update-main">
              <header className="update-head">
                <div>
                  <h2 id="update-title" aria-live="polite">{title}</h2>
                  {compact ? <p>TimerBox {versionText(current)}{lastCheckedAt && " · " + formatCheckedAt(lastCheckedAt)}</p>
                    : metadata && !installing && <p>{metadata}</p>}
                </div>
                {!blocked && <button className="icon-btn" onClick={close} aria-label="关闭"><X size={18} /></button>}
              </header>
              <UpdateProgress state={state} percent={percent} speed={speed} sourceIndex={sourceIndex} />
              {installing && <div className="update-progress"><div className="update-track"><div className="update-bar indeterminate" role="progressbar" aria-label={title} /></div></div>}
              {(!compact || upToDate) && (
                <div className="update-body" tabIndex={0} role="region" aria-label="更新内容" key={phase}>
                  {installing ? <p>{ready ? "更新已安装，正在重新打开 TimerBox。" : "安装完成后软件会自动重启。如果长时间没有反应，请检查系统是否在等待确认权限。"}</p> : (
                    <>
                      {policy && <section className="update-policy"><strong>最低支持版本 {versionText(policy.min)}</strong><p>{policy.message}</p></section>}
                      {linkFailed && <p className="update-error">无法打开发布页，请复制地址到浏览器中打开。<br />{RELEASES_URL}</p>}
                      {ready && <p role="alert">{state.error}</p>}
                      {failed && <div className="update-error" role="alert">
                        <strong>{updateErrorHint(state.errorKind)}</strong>
                        {state.error && <details><summary>查看错误详情</summary><p>{state.error}</p></details>}
                      </div>}
                      {upToDate && !forced && <p>{updateErrorHint(state.errorKind)}</p>}
                      {phase === "staged" && <p className="update-cached">{state.offline ? "当前离线，将使用已通过签名校验的本地安装包。" : state.cached
                        ? "安装包已在本地（" + humanSize(state.total) + "），无需重新下载。"
                        : "安装包已准备好，安装完成后将自动重启。"}</p>}
                      {info && !failed && !upToDate && <ReleaseNotes info={info} />}
                    </>
                  )}
                </div>
              )}
              {staged && <ActivityHint safety={safety} rejected={busyTask} />}
              {(!compact || phase !== "checking") && (
                <div className="update-actions">
                  {!installing && (!downloading || forced) && !compact && (
                    <button className="update-release" onClick={openReleasePage}>查看发布页<ArrowUpRight size={14} /></button>
                  )}
                  {!installing && forced && <button className="btn btn-ghost" onClick={refreshPolicy}>重新检查策略</button>}
                  {blocked && <button className="btn btn-ghost" onClick={quitApp}>退出软件</button>}
                  {staged && (safety.state === "unknown" || (conflict && !confirmed)) && <button className="btn btn-ghost" onClick={() => void refresh()}>重新检查任务</button>}
                  {!blocked && (staged || phase === "available") && <>
                    {!conflict && !retryInstall && !update.isDismissed(version) && <button className="btn btn-ghost" onClick={() => { update.ignore(); close(); }}>忽略此版本</button>}
                    <button className="btn btn-ghost" ref={wait} onClick={() => { close(); setWaiting(conflict); }}>{conflict ? "等它跑完" : "稍后更新"}</button>
                  </>}
                  {installing ? null : downloading ? (<>
                    {!forced && <button className="btn btn-ghost" onClick={close}>后台继续</button>}
                    {phase === "downloading" && <button className="btn btn-ghost" onClick={cancel}>取消下载</button>}
                  </>) : staged ? (
                    <button className={conflict ? "btn btn-danger" : "btn btn-primary"} disabled={conflict && !confirmed}
                      onClick={() => install(conflict ? confirmed : undefined)}>
                      {conflict ? forced ? "确认中断并更新" : "仍要更新" : ready ? "重试重启" : retryInstall ? "重试安装" : "安装并重启"}
                    </button>
                  ) : failed ? (
                    <button className="btn btn-primary" onClick={retryDownload ? download : check}>
                      {retryDownload ? state.errorKind === "signature" ? "重新下载" : "继续下载" : "重试"}
                    </button>
                  ) : forced || phase === "available" ? (
                    <button className="btn btn-primary" onClick={download} disabled={busy}>
                      <Download size={16} />{busy ? busyLabel : "下载更新"}
                    </button>
                  ) : <button className="btn btn-ghost" onClick={check}>重新检查</button>}
                </div>
              )}
            </div>
          </div>
        </div>
      )}
    </>
  );
}
