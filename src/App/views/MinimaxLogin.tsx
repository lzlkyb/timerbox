import { forwardRef, useEffect, useImperativeHandle, useRef, useState } from "react";
import { Check, Copy, ExternalLink, Loader2, LogIn, ShieldCheck } from "lucide-react";
import { api } from "../../api";
import type { TaskCreatePlan } from "./TaskCreateModal";

interface Props {
  /** 昵称；留空时登录成功后用账号标识 */
  alias: string;
  /** 已存在的账号任务 id，登录流程里表示「更新授权」 */
  target?: string;
  /** 新建任务时用户填的名称与执行时点；更新授权时不传（保留原计划） */
  plan?: TaskCreatePlan;
  /** 登录成功、凭据已落盘并建好任务 / 更新好授权 */
  onDone: (taskId: string) => void;
  notify: (message: string, level?: "info" | "error") => void;
  /** 登录面板自己的按钮是否显示；弹窗底部主按钮接管时隐藏，避免两个入口 */
  showTrigger?: boolean;
  /** 正在等待登录 / 保存：由调用方据此停住自己的主按钮 */
  onBusy?: (busy: boolean) => void;
}

export interface MinimaxLoginHandle {
  /** 由底部主按钮触发：申请设备码并打开确认页 */
  start: () => void;
}

type Phase =
  | { kind: "idle" }
  | { kind: "waiting"; state: string; userCode: string; url: string; interval: number }
  | { kind: "saving"; state: string }
  | { kind: "failed"; state: string; login: string; message: string };

/** 账号昵称上限与后端 `display_name` 校验保持一致（24 字） */
function clipAlias(value: string): string {
  return Array.from(value.trim()).slice(0, 24).join("");
}

/**
 * MiniMax Code 授权面板。
 *
 * MiniMax Code 走官方 OAuth 2.0 设备授权（RFC 8628），不需要密码、也不读取本机
 * 客户端凭据：后端向 MiniMax 申请一组一次性 `user_code` 与确认地址，用户在浏览器
 * 打开确认页输入/确认后，后端轮询换到 access_token + refresh_token 并自检一次
 * 今日签到状态，随后保存凭据并建好任务（或更新授权）。
 *
 * 轮询在前端做：组件卸载或取消时能立刻停掉，不在后端留定时器。
 */
const MinimaxLogin = forwardRef<MinimaxLoginHandle, Props>(function MinimaxLogin(
  { alias, target, plan, onDone, notify, showTrigger = true, onBusy },
  ref,
) {
  const [phase, setPhase] = useState<Phase>({ kind: "idle" });
  const [copied, setCopied] = useState(false);
  const cancelled = useRef(false);
  const starting = useRef(false);
  // 已经尝试过自动保存的登录会话（state）：失败后不再无限重试，改为展示重试按钮
  const attempted = useRef<string | null>(null);

  useEffect(() => {
    cancelled.current = false;
    return () => {
      cancelled.current = true;
      // 用户取消时通知后端释放会话；不影响已保存的凭据
      if (window) void api.cancelMinimaxLogin().catch(() => {});
    };
  }, []);

  useEffect(() => {
    onBusy?.(phase.kind === "waiting" || phase.kind === "saving");
  }, [phase.kind, onBusy]);

  // 组件卸载（例如中途切换了签到平台）时把调用方的主按钮解除锁定
  useEffect(() => () => onBusy?.(false), [onBusy]);

  async function start() {
    if (starting.current) return;
    starting.current = true;
    onBusy?.(true);
    try {
      const started = await api.startMinimaxLogin();
      if (cancelled.current) return;
      setCopied(false);
      setPhase({
        kind: "waiting",
        state: started.state,
        userCode: started.user_code,
        url: started.url,
        interval: started.interval,
      });
      // 设备授权网页由系统浏览器打开；打开失败不拦截，用户可点下面地址手动打开。
      void api.openUrl(started.url).catch(() => {});
    } catch (error) {
      if (!cancelled.current) { onBusy?.(false); notify(String(error), "error"); }
    } finally {
      starting.current = false;
    }
  }

  useImperativeHandle(ref, () => ({ start: () => void start() }));

  async function cancel() {
    setPhase({ kind: "idle" });
    await api.cancelMinimaxLogin().catch(() => {});
  }

  async function copyCode(code: string) {
    try {
      await navigator.clipboard.writeText(code);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    } catch {
      /* 复制失败不影响用户手动输入 */
    }
  }

  async function commit(state: string, login: string) {
    setPhase({ kind: "saving", state });
    try {
      const taskId = await api.commitMinimaxLogin({
        state,
        // 更新已有账号时昵称留空沿用原名，不因重新登录改掉用户起的名字
        alias: clipAlias(alias) || (target ? "" : clipAlias(login) || "主号"),
        target,
        plan,
      });
      if (!cancelled.current) onDone(taskId);
    } catch (error) {
      if (cancelled.current) return;
      const message = String(error);
      setPhase({ kind: "failed", state, login, message });
      notify(message, "error");
    }
  }

  // 等待授权：按服务端给的 interval 轮询，最多 5 分钟
  useEffect(() => {
    if (phase.kind !== "waiting") return;
    const state = phase.state;
    let intervalMs = Math.max(1000, phase.interval * 1000);
    let stopped = false;
    const deadline = Date.now() + 5 * 60 * 1000;
    let timer = 0;

    async function step() {
      if (stopped || cancelled.current) return;
      if (Date.now() > deadline) {
        setPhase({ kind: "idle" });
        void api.cancelMinimaxLogin().catch(() => {});
        notify("登录超时，请重新点击登录", "error");
        return;
      }
      try {
        const result = await api.pollMinimaxLogin(state);
        if (stopped || cancelled.current) return;
        if (result.status === "ready") {
          // 授权已完成：直接保存并收尾，用户不用再点一次确认
          if (attempted.current !== state) {
            attempted.current = state;
            void commit(state, result.login);
          }
          return;
        }
        if (result.status === "failed") {
          setPhase({ kind: "idle" });
          notify(result.reason, "error");
          return;
        }
        // 服务端要求放慢轮询（slow_down）时会给出新的间隔
        if (typeof result.interval === "number" && result.interval > 0) {
          intervalMs = Math.max(1000, result.interval * 1000);
        }
      } catch (error) {
        // 网络抖动不该打断整个登录：下一轮再试，直到超时
        if (!stopped) console.warn("MiniMax 登录轮询失败", error);
      }
      timer = window.setTimeout(() => void step(), intervalMs);
    }

    void step();
    return () => {
      stopped = true;
      window.clearTimeout(timer);
    };
    // notify / commit 由调用方保证引用稳定；换 state 才是要重开轮询的信号
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [phase]);

  if (phase.kind === "saving") {
    return (
      <div className="wb-login wb-login-waiting" role="status">
        <p className="wb-login-title">
          <Loader2 size={16} className="wb-spin" aria-hidden="true" />
          已授权，正在保存账号…
        </p>
      </div>
    );
  }

  if (phase.kind === "failed") {
    return (
      <div className="wb-login wb-login-waiting" role="alert">
        <p className="wb-login-title">已授权，但账号保存失败</p>
        <p className="hint" role="alert">{phase.message}</p>
        <div className="modal-actions">
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => void commit(phase.state, phase.login)}
          >
            重试保存
          </button>
        </div>
      </div>
    );
  }

  if (phase.kind === "waiting") {
    return (
      <div className="wb-login wb-login-waiting" role="status">
        <p className="wb-login-title">
          <Loader2 size={16} className="wb-spin" aria-hidden="true" />
          请在浏览器中确认授权 MiniMax Code
        </p>
        <p className="hint">页面会要求确认或输入下面的授权码；确认后这里会自动保存。</p>
        <div className="wb-login-url">
          <code className="mm-code" aria-label="设备授权码">{phase.userCode}</code>
          <button type="button" className="icon-btn" title="复制授权码" aria-label="复制授权码"
            onClick={() => void copyCode(phase.userCode)}>
            {copied ? <Check size={16} aria-hidden="true" /> : <Copy size={16} aria-hidden="true" />}
          </button>
        </div>
        <div className="wb-login-url">
          <code title={phase.url}>{phase.url}</code>
          <button type="button" className="icon-btn" title="重新打开确认页" aria-label="重新打开确认页"
            onClick={() => void api.openUrl(phase.url).catch(() => notify("无法打开浏览器，请手动访问上面的地址", "error"))}>
            <ExternalLink size={16} aria-hidden="true" />
          </button>
        </div>
        <div className="modal-actions">
          <button type="button" className="btn btn-ghost" onClick={() => void cancel()}>
            取消
          </button>
        </div>
      </div>
    );
  }

  return (
    <div className="wb-login">
      {showTrigger && (
        <button type="button" className="btn btn-primary wb-login-btn" onClick={() => void start()}>
          <LogIn size={16} aria-hidden="true" />
          {target ? "重新登录并更新" : "登录 MiniMax Code"}
        </button>
      )}
      <div className="create-notice">
        <ShieldCheck size={19} aria-hidden="true" />
        <div><b>在浏览器确认 MiniMax 设备授权码</b>
          <p className="hint">凭据加密保存在本机，到期自动续期。同一账号只会有一个刷新渠道，请勿同时在 MiniMax 桌面端与本软件登录。</p>
        </div>
      </div>
    </div>
  );
});

export default MinimaxLogin;
