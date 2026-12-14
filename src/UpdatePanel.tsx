import { useEffect, useRef, useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { ArrowUpCircle, X } from "lucide-react";
import { busyWarning, progressPercent, updateErrorHint } from "./api";
import ReleaseNotes from "./ReleaseNotes";
import type { UpdateController } from "./useUpdate";
import { useUpdateRestartSafety } from "./useUpdateRestartSafety";
import ActivityHint, { needsForce } from "./update/ActivityHint";
import UpdateProgress from "./update/UpdateProgress";
import { formatCheckedAt, humanSize } from "./update/progress";

const RELEASES_URL = "https://github.com/lzlkyb/timerbox/releases/latest";

interface Props {
  update: UpdateController;
}

/**
 * 更新徽章 + 弹窗 + 强制更新遮罩。
 *
 * 三种形态由 `phase` 驱动，不额外维护本地 UI 状态：
 * - available / downloading / staged / error → 弹窗
 * - installing → 全屏遮罩（此时不该允许任何操作）
 * - 强制更新 → 不可关闭的遮罩
 */
export default function UpdatePanel({ update }: Props) {
  const {
    state,
    busy,
    busyLabel,
    busyTask,
    speed,
    sourceIndex,
    policy,
    lastCheckedAt,
    openSignal,
    check,
    download,
    install,
    cancel,
    dismiss,
    refreshPolicy,
    quitApp,
  } = update;
  const [open, setOpen] = useState(false);

  // 设置页的状态胶囊点一下要能回到弹框。用递增信号而不是布尔：
  // 用户关掉之后又点一次，布尔还是 true，弹不出来。
  useEffect(() => {
    if (!openSignal) return;
    setOpen(true);
  }, [openSignal]);

  // 只在弹窗打开时轮询。关着的时候问「有没有任务在跑」没有意义，白耗 IPC。
  // 结论用于**点之前**就告诉用户：现在更新会打断什么。
  const { safety } = useUpdateRestartSafety(open);

  const percent = progressPercent(state);
  const forced = policy !== null;
  // 版本在「看到更新」和「点下载」之间被撤回：不是故障，标题别说成「更新失败」
  const upToDate = state.phase === "error" && state.errorKind === "up-to-date";
  // 强制遮罩下没有「稍后」可选，只认后端当场拒绝的那条
  const warn = busyTask ? busyWarning(busyTask) : null;
  const mustForce = needsForce(safety, busyTask);

  const close = () => {
    dismiss();
    setOpen(false);
  };

  // 弹窗打开期间：Escape 关闭（忙碌时不行），Tab 在弹窗内循环，
  // 焦点落在弹窗上而不是留在背后的页面上；关闭后把焦点还回原处。
  // dismiss / busy 用 ref 拿最新值：effect 只在打开/关闭时挂卸，
  // 免得 busy 一变就重新抢焦点。
  const cardRef = useRef<HTMLDivElement>(null);
  const busyRef = useRef(busy);
  busyRef.current = busy;
  const dismissRef = useRef(dismiss);
  dismissRef.current = dismiss;
  useEffect(() => {
    if (!open) return;
    const previous = document.activeElement as HTMLElement | null;
    const card = cardRef.current;
    card?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        if (!busyRef.current) {
          e.preventDefault();
          dismissRef.current();
          setOpen(false);
        }
        return;
      }
      if (e.key !== "Tab" || !card) return;
      const focusable = Array.from(
        card.querySelectorAll<HTMLElement>(
          'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
        ),
      ).filter((el) => el.getClientRects().length > 0);
      if (focusable.length === 0) {
        e.preventDefault();
        card.focus();
        return;
      }
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const active = document.activeElement as HTMLElement | null;
      if (e.shiftKey) {
        if (active === first || !card.contains(active)) {
          e.preventDefault();
          last.focus();
        }
      } else if (active === last || !card.contains(active)) {
        e.preventDefault();
        first.focus();
      }
    };
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("keydown", onKey);
      previous?.focus?.();
    };
  }, [open]);

  const openReleasePage = () => {
    void openUrl(RELEASES_URL).catch(() => {
      /* 浏览器打不开时用户仍可从设置里看到版本号 */
    });
  };

  // 安装阶段优先于强制遮罩。但**不能只给一句话**：安装器可能卡在 UAC、
  // 杀软拦截或文件替换上，几十秒没有反应时用户必须能判断「是在装」还是
  // 「已经死了」，并且要有退出通道 —— 否则只能强杀进程。
  if (state.phase === "installing") return (
    <div className="update-gate"><div className="update-gate-card" role="dialog" aria-modal="true" aria-label="正在安装更新">
      <h2>正在安装更新</h2>
      <p>安装完成后软件会自动重启。如果长时间没有反应，可能是系统在等你确认权限。</p>
      <div className="update-progress">
        <div className="update-bar indeterminate" />
        <span className="update-size">安装中，请稍候</span>
      </div>
      <div className="update-actions">
        <button className="btn btn-ghost" onClick={quitApp}>
          退出软件
        </button>
      </div>
    </div></div>
  );

  // ---- 强制更新遮罩：提供策略刷新、手动下载与退出 ----
  if (forced) {
    const current = policy.currentVersion ?? state.info?.currentVersion ?? "未知";
    return (
      <div className="update-gate">
        <div className="update-gate-card" role="dialog" aria-modal="true" aria-label="需要更新后才能继续使用">
          <h2>需要更新后才能继续使用</h2>
          <p>{policy.message}</p>
          <p className="muted">
            最低支持版本 <code>{policy.min}</code>，当前版本 <code>{current}</code>
          </p>
          <UpdateProgress state={state} percent={percent} speed={speed} sourceIndex={sourceIndex} />
          <div className="update-actions">
            {state.phase === "staged" ? (
              <button className="btn btn-primary" onClick={() => install(false)}>
                安装并重启
              </button>
            ) : state.phase === "downloading" ? (
              <button className="btn btn-ghost" onClick={cancel}>
                取消下载
              </button>
            ) : (
              <button className="btn btn-primary" onClick={download} disabled={busy}>
                {busy ? busyLabel : "下载更新"}
              </button>
            )}
            <button className="btn btn-ghost" onClick={refreshPolicy}>
              重新检查策略
            </button>
            <button className="btn btn-ghost" onClick={openReleasePage}>打开发布页</button>
            <button className="btn btn-ghost" onClick={quitApp}>
              退出软件
            </button>
          </div>
          {warn && (
            <div className="update-warn">
              <strong>{warn.title}</strong>
              <p>{warn.consequence}</p>
              <button className="btn btn-danger" onClick={() => install(true)}>确认中断并更新</button>
            </div>
          )}
          {state.error && (
            <p className="update-error">
              {state.error}　
              <button className="link-btn" onClick={check}>
                重试
              </button>
            </p>
          )}
        </div>
      </div>
    );
  }

  return (
    <>
      {!open && (
        <button className="update-badge" data-phase={state.phase} title={formatCheckedAt(lastCheckedAt)} onClick={() => {
          setOpen(true);
          if (state.phase === "idle") check();
        }}>
          <ArrowUpCircle size={14} aria-hidden="true" />
          {state.phase === "available" || state.phase === "staged"
            ? `有新版本 ${state.info?.version ?? ""}`
            : busy
              ? busyLabel
              : state.phase === "error"
                ? "更新检查失败"
                : "软件更新"}
        </button>
      )}

      {open && (
        <div className="update-overlay" onClick={() => !busy && close()}>
          <div
            className="update-card"
            ref={cardRef}
            role="dialog"
            aria-modal="true"
            aria-labelledby="update-title"
            tabIndex={-1}
            onClick={(e) => e.stopPropagation()}
          >
            <div className="update-head">
              <h3 id="update-title">
                {state.phase === "staged"
                  ? "更新已就绪"
                  : upToDate
                    ? "当前已是最新版本"
                    : state.phase === "error"
                      ? "更新失败"
                      : state.phase === "idle" ? "当前已是最新版本" : state.phase === "checking" ? "正在检查更新" : `发现新版本 ${state.info?.version ?? ""}`}
              </h3>
              {!busy && (
                <button className="icon-btn" onClick={close} title="关闭" aria-label="关闭">
                  <X size={18} aria-hidden="true" />
                </button>
              )}
            </div>

            {state.info && (
              <p className="update-versions muted">
                当前 {state.info.currentVersion} → 最新 {state.info.version}
                {state.info.date ? ` · ${state.info.date.slice(0, 10)}` : ""}
              </p>
            )}

            <div className="update-body" tabIndex={0} role="region" aria-label="更新内容">
              {state.info && state.phase !== "error" && <ReleaseNotes info={state.info} />}
              <UpdateProgress state={state} percent={percent} speed={speed} sourceIndex={sourceIndex} />

              {state.phase === "downloading" && (
                <div className="update-actions">
                  <button className="btn btn-ghost" onClick={cancel}>
                    取消下载
                  </button>
                </div>
              )}

              {/* 重启后从磁盘恢复「已下载」，用户会疑惑「我什么时候下的」——说明白 */}
              {state.phase === "staged" && state.cached && (
                <p className="muted update-cached">
                  安装包已在本地（{humanSize(state.total)}），无需重新下载。
                </p>
              )}

              {state.phase === "error" && !upToDate && (
                <p className="update-error">
                  {state.error ?? "未知错误"}
                  <br />
                  <span className="muted">{updateErrorHint(state.errorKind)}</span>
                </p>
              )}
              {upToDate && <p className="muted">{updateErrorHint(state.errorKind)}</p>}
            </div>

            {/* 固定区，不随内容滚动：代价说明必须挨着按钮，否则用户滚下去只看到
                「安装并重启」，点完才发现任务被打断。 */}
            <ActivityHint safety={safety} rejected={busyTask} />

            {/* 下载中不显示这组按钮：取消下载在滚动区里，避免与「稍后更新」并排混淆 */}
            {state.phase !== "downloading" && (
              <div className="update-actions">
                {state.phase === "staged" ? (
                  mustForce && busyTask ? (
                    // 后端当场拒过：两条路各给一个按钮，比让主按钮改个名字清楚
                    <>
                      <button className="btn btn-ghost" onClick={close}>等它跑完</button>
                      <button className="btn btn-danger" onClick={() => install(true)}>仍要更新</button>
                    </>
                  ) : (
                    <button
                      className={`btn ${mustForce ? "btn-danger" : "btn-primary"}`}
                      onClick={() => install(mustForce)}
                    >
                      {mustForce ? "仍要更新" : "安装并重启"}
                    </button>
                  )
                ) : state.phase === "error" ? (
                  <button
                    className="btn btn-primary"
                    onClick={() => {
                      dismiss();
                      check();
                    }}
                  >
                    {upToDate ? "重新检查" : "重试"}
                  </button>
                ) : state.phase === "available" ? (
                  <button className="btn btn-primary" onClick={download} disabled={busy}>
                    下载更新
                  </button>
                ) : null}
                {/* 有忙碌警告时不再给「稍后更新」：它和「等它跑完」是同一件事，
                    并排放两个会让人以为有区别 */}
                {(state.phase === "available" || state.phase === "staged") && !busyTask && (
                  <button className="btn btn-ghost" onClick={close}>稍后更新</button>
                )}
                <button className="btn btn-ghost" onClick={check} disabled={busy}>
                  重新检查
                </button>
                <button className="btn btn-ghost" onClick={openReleasePage}>
                  打开发布页
                </button>
              </div>
            )}

            <p className="update-checked muted">{formatCheckedAt(lastCheckedAt)}</p>
          </div>
        </div>
      )}
    </>
  );
}
