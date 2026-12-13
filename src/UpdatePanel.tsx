import { useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { ArrowUpCircle, X } from "lucide-react";
import { busyWarning, progressPercent, updateErrorHint } from "./api";
import ReleaseNotes from "./ReleaseNotes";
import type { UpdateController } from "./useUpdate";

const RELEASES_URL = "https://github.com/lzlkyb/timerbox/releases/latest";

interface Props {
  update: UpdateController;
}

/** 字节数转人读格式。总量未知时不显示，避免出现 "0 / 0 B"。 */
function humanSize(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(0)} KB`;
  return `${(n / 1024 / 1024).toFixed(1)} MB`;
}

/** 速度转人读格式。低于 1KB/s 视为还没开始（首字节都没到）。 */
function humanSpeed(bytesPerSec: number): string {
  if (!Number.isFinite(bytesPerSec) || bytesPerSec < 1024) return "";
  if (bytesPerSec < 1024 * 1024) return `${(bytesPerSec / 1024).toFixed(0)} KB/s`;
  return `${(bytesPerSec / 1024 / 1024).toFixed(2)} MB/s`;
}

function formatCheckedAt(time: number | null): string {
  if (!time) return "尚未检查";
  const d = new Date(time);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `上次检查 ${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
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
    check,
    download,
    install,
    cancel,
    dismiss,
    refreshPolicy,
    quitApp,
  } = update;
  const [open, setOpen] = useState(false);

  // 普通更新只显示入口，不因后台检查/恢复缓存强弹；强制策略单独决定遮罩。

  const percent = progressPercent(state);
  const forced = policy !== null;
  const speedLabel = humanSpeed(speed);
  // 版本在「看到更新」和「点下载」之间被撤回：不是故障，标题别说成「更新失败」
  const upToDate = state.phase === "error" && state.errorKind === "up-to-date";
  const warn = busyTask ? busyWarning(busyTask) : null;

  const close = () => {
    dismiss();
    setOpen(false);
  };

  const openReleasePage = () => {
    void openUrl(RELEASES_URL).catch(() => {
      /* 浏览器打不开时用户仍可从设置里看到版本号 */
    });
  };

  // 安装阶段优先于强制遮罩。但**不能只给一句话**：安装器可能卡在 UAC、
  // 杀软拦截或文件替换上，几十秒没有反应时用户必须能判断「是在装」还是
  // 「已经死了」，并且要有退出通道 —— 否则只能强杀进程。
  if (state.phase === "installing") return (
    <div className="update-gate"><div className="update-gate-card">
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
        <div className="update-gate-card">
          <h2>需要更新后才能继续使用</h2>
          <p>{policy.message}</p>
          <p className="muted">
            最低支持版本 <code>{policy.min}</code>，当前版本 <code>{current}</code>
          </p>
          {state.phase === "downloading" && (
            <div className="update-progress">
              <div
                className={`update-bar ${percent === null ? "indeterminate" : ""}`}
                style={percent === null ? undefined : { width: `${percent}%` }}
              />
              <span className="update-size">
                {percent === null
                  ? humanSize(state.downloaded)
                  : `${percent}% · ${humanSize(state.downloaded)}`}
                {speedLabel && ` · ${speedLabel}`}
              </span>
            </div>
          )}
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
          <div className="update-card" onClick={(e) => e.stopPropagation()}>
            <div className="update-head">
              <h3>
                {state.phase === "staged"
                  ? "更新已就绪"
                  : upToDate
                    ? "当前已是最新版本"
                    : state.phase === "error"
                      ? "更新失败"
                      : state.phase === "idle" ? "当前已是最新版本" : state.phase === "checking" ? "正在检查更新" : `发现新版本 ${state.info?.version ?? ""}`}
              </h3>
              {!busy && (
                <button className="icon-btn" onClick={close} title="关闭">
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

              {state.phase === "downloading" && (
                <>
                  <div className="update-progress">
                    <div
                      className={`update-bar ${percent === null ? "indeterminate" : ""}`}
                      style={percent === null ? undefined : { width: `${percent}%` }}
                    />
                    <span className="update-size">
                      {percent === null
                        ? humanSize(state.downloaded)
                        : `${percent}% · ${humanSize(state.downloaded)}`}
                      {speedLabel && ` · ${speedLabel}`}
                      {sourceIndex > 1 && ` · 已切换到第 ${sourceIndex} 个源`}
                    </span>
                  </div>
                  <div className="update-actions">
                    <button className="btn btn-ghost" onClick={cancel}>
                      取消下载
                    </button>
                  </div>
                </>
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

              {warn && (
                <div className="update-warn">
                  <strong>{warn.title}</strong>
                  <p>{warn.consequence}</p>
                  <div className="update-actions">
                    <button className="btn btn-ghost" onClick={() => install(false)}>
                      等它跑完
                    </button>
                    <button className="btn btn-danger" onClick={() => install(true)}>
                      仍要更新
                    </button>
                  </div>
                </div>
              )}
            </div>

            {!busyTask && state.phase !== "downloading" && (
              <div className="update-actions">
                {state.phase === "staged" ? (
                  <button className="btn btn-primary" onClick={() => install(false)}>
                    安装并重启
                  </button>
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
                {(state.phase === "available" || state.phase === "staged") && (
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
