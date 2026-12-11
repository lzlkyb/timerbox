import { useEffect, useState } from "react";
import { api, progressPercent, updateErrorHint } from "./api";
import type { UpdateController } from "./useUpdate";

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
    check,
    download,
    install,
    dismiss,
  } = update;
  const [open, setOpen] = useState(false);
  const [policy, setPolicy] = useState<{ message: string; min: string } | null>(null);

  // 启动时判定一次强制更新。放在这里而不是 App：只有它关心这个结果
  useEffect(() => {
    api
      .getUpdatePolicy()
      .then(setPolicy)
      .catch(() => {
        /* 判定失败按「不强制」处理，不能因为策略拉不到就打不开软件 */
      });
  }, []);

  // 有更新可装时自动展开，否则用户可能永远注意不到徽章
  useEffect(() => {
    if (state.phase === "available" || state.phase === "staged") setOpen(true);
  }, [state.phase]);

  const percent = progressPercent(state);
  const forced = policy !== null;
  const speedLabel = humanSpeed(speed);

  // ---- 强制更新遮罩：不可关闭，只能更新 ----
  if (forced) {
    return (
      <div className="update-gate">
        <div className="update-gate-card">
          <h2>需要更新后才能继续使用</h2>
          <p>{policy.message}</p>
          <p className="muted">
            最低支持版本 <code>{policy.min}</code>，当前版本{" "}
            <code>{state.info?.currentVersion ?? "未知"}</code>
          </p>
          {state.phase === "downloading" && (
            <div className="update-progress">
              <div
                className={`update-bar ${percent === null ? "indeterminate" : ""}`}
                style={percent === null ? undefined : { width: `${percent}%` }}
              />
            </div>
          )}
          <div className="update-actions">
            {state.phase === "staged" ? (
              <button className="btn btn-primary" onClick={() => install(true)}>
                安装并重启
              </button>
            ) : state.phase === "downloading" ? (
              <button className="btn btn-ghost" disabled>
                {busyLabel}
              </button>
            ) : (
              <button className="btn btn-primary" onClick={download} disabled={busy}>
                {busy ? busyLabel : "下载更新"}
              </button>
            )}
          </div>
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
      {/* 徽章：只在真的有更新时出现 */}
      {(state.phase === "available" || state.phase === "staged") && !open && (
        <button className="update-badge" onClick={() => setOpen(true)}>
          有新版本 {state.info?.version}
        </button>
      )}

      {open && (
        <div className="update-overlay" onClick={() => !busy && setOpen(false)}>
          <div className="update-card" onClick={(e) => e.stopPropagation()}>
            <div className="update-head">
              <h3>
                {state.phase === "staged"
                  ? "更新已就绪"
                  : state.phase === "error"
                    ? "更新失败"
                    : `发现新版本 ${state.info?.version ?? ""}`}
              </h3>
              {!busy && (
                <button className="icon-btn" onClick={() => setOpen(false)} title="关闭">
                  ×
                </button>
              )}
            </div>

            {state.info && (
              <p className="update-versions muted">
                当前 {state.info.currentVersion} → 最新 {state.info.version}
                {state.info.date ? ` · ${state.info.date.slice(0, 10)}` : ""}
              </p>
            )}

            {state.info?.body && state.phase !== "error" && (
              <pre className="update-notes">{state.info.body}</pre>
            )}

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
                  {sourceIndex > 1 && ` · 已切换到第 ${sourceIndex} 个源`}
                </span>
              </div>
            )}

            {/* 重启后从磁盘恢复「已下载」，用户会疑惑「我什么时候下的」——说明白 */}
            {state.phase === "staged" && state.cached && (
              <p className="muted update-cached">
                安装包已在本地（{humanSize(state.total)}），无需重新下载。
              </p>
            )}

            {state.phase === "error" && (
              <p className="update-error">
                {state.error ?? "未知错误"}
                <br />
                <span className="muted">{updateErrorHint(state.errorKind)}</span>
              </p>
            )}

            {busyTask && (
              <div className="update-warn">
                <strong>正在执行「{busyTask}」</strong>
                <p>现在安装会中断这次执行，云端步数可能只写了一半。</p>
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

            {!busyTask && (
              <div className="update-actions">
                {state.phase === "staged" ? (
                  <button className="btn btn-primary" onClick={() => install(false)}>
                    安装并重启
                  </button>
                ) : state.phase === "downloading" ? (
                  <button className="btn btn-ghost" disabled>
                    {busyLabel}
                  </button>
                ) : state.phase === "error" ? (
                  <button className="btn btn-primary" onClick={() => { dismiss(); check(); }}>
                    重试
                  </button>
                ) : (
                  <button className="btn btn-primary" onClick={download} disabled={busy}>
                    {busy ? busyLabel : "下载更新"}
                  </button>
                )}
              </div>
            )}
          </div>
        </div>
      )}

      {state.phase === "installing" && (
        <div className="update-gate">
          <div className="update-gate-card">
            <h2>正在安装更新</h2>
            <p>安装完成后软件会自动重启，请勿关闭。</p>
          </div>
        </div>
      )}
    </>
  );
}
