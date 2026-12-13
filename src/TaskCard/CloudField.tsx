import type { CloudCred } from "../api";

/**
 * 「由云端执行」下面那行说明：开启之前先讲清楚这意味着什么。
 *
 * 文案跟着开关与凭据状态走 —— 云端拿的是哪份账号、本地换过没有，都在这里说，
 * 因为用户第二天收到的通知只会说「登录失败」。
 */
const CLOUD_HINT =
  "电脑关机时由云端按计划代为执行；开启会把该站点的登录会话加密上传到你的云端服务器（Zepp 则是账号密码），可随时关闭并删除。";

interface Props {
  taskId: string;
  /** 站点签到：上传时要开一次无头浏览器读会话，耗时文案不一样 */
  checkin: boolean;
  /** 能不能开云端执行。已经开着的永远留开关 —— 总得关得掉 */
  offered: boolean;
  on: boolean;
  busy: "on" | "off" | null;
  /** 条件不满足的原因（`cloudBlockReason`） */
  reason: string | null;
  /** 上一次开关没成时后端给的原因：留在卡片上，不像 toast 那样一闪而过 */
  error: string | null;
  /** 云端手里拿着谁的账号 */
  cred?: CloudCred;
  onToggle: (enabled: boolean) => void;
  /** 重新上传凭据：上次没传上去时的补救 */
  onRetry?: () => void;
}

/** 任务卡上的「执行位置」：开关、上传进度、云端用的是哪个账号、以及各类原因。 */
export default function CloudField({
  taskId,
  checkin,
  offered,
  on,
  busy,
  reason,
  error,
  cred,
  onToggle,
  onRetry,
}: Props) {
  if (!offered) {
    return <p className="hint">{reason}</p>;
  }
  return (
    <div className="field">
      <span>执行位置</span>
      <div className="toggle-row">
        <label className="switch">
          <input
            type="checkbox"
            role="switch"
            aria-label="由云端执行"
            aria-describedby={`cloud-hint-${taskId}`}
            checked={on}
            disabled={busy !== null}
            onChange={(e) => onToggle(e.target.checked)}
          />
          <span className="track" />
        </label>
        <span className="muted" aria-live="polite">
          {busy === null ? (
            on ? "云端执行" : "这台电脑"
          ) : (
            <>
              <span className="spinner" aria-hidden="true" />
              {busy === "on"
                ? checkin
                  ? "正在读取站点登录会话并上传…"
                  : "正在上传账号信息…"
                : "正在关闭…"}
            </>
          )}
        </span>
      </div>
      <p className="hint" id={`cloud-hint-${taskId}`}>
        {CLOUD_HINT}
      </p>
      {/* 云端手里拿的是哪个账号：本地换了账号而云端还是旧的时候，用户只会在
          第二天收到一条「登录失败」。这里先说出来，并给一键补救 */}
      {on && cred?.label ? (
        <p className="hint task-cloud-cred">
          云端使用：{cred.label}
          {cred.current && cred.current !== cred.label ? (
            <>
              {" · "}本地已换成 {cred.current}，
              <button
                type="button"
                className="btn btn-ghost btn-sm"
                onClick={onRetry}
                disabled={busy !== null}
              >
                重新上传
              </button>
            </>
          ) : null}
        </p>
      ) : null}
      {/* 已经开着、可条件已经不满足：多半是别处的修改绕过了检查。说出来，别让它悄悄不跑 */}
      {on && reason && (
        <p className="hint task-cloud-error" role="alert">
          云端执行的条件已不满足：{reason}
        </p>
      )}
      {error && (
        <p className="hint task-cloud-error" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}
