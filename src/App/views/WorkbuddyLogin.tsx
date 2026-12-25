import { forwardRef, useEffect, useImperativeHandle, useRef, useState } from "react";
import { ExternalLink, Loader2, LogIn, ShieldCheck } from "lucide-react";
import { api } from "../../api";
import type { TaskCreatePlan } from "./TaskCreateModal";

interface Props {
  site: "workbuddy" | "workbuddy-ai";
  /** 昵称；留空时登录成功后用账号昵称或邮箱 */
  alias: string;
  /** 已存在的账号任务 id，登录流程里表示「换授权」 */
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

export interface WorkbuddyLoginHandle {
  /** 由底部主按钮触发：打开浏览器并开始等待登录结果 */
  start: () => void;
}

type Phase =
  | { kind: "idle" }
  | { kind: "waiting"; state: string; url: string }
  | { kind: "saving"; state: string }
  | { kind: "failed"; state: string; name: string; email: string; message: string };

/** 账号昵称上限与后端 `display_name` 校验保持一致（24 字） */
function clipAlias(value: string): string {
  return Array.from(value.trim()).slice(0, 24).join("");
}

/**
 * WorkBuddy 登录面板。
 *
 * 用户不该去浏览器里翻访问令牌 —— 这里复刻官方桌面端的做法：申请会话、打开系统
 * 浏览器、后台轮询。登录成功后直接保存并建好任务（或更新授权），不需要再点确认。
 *
 * 轮询在前端做而不是后端：后端一旦起定时器，窗口关掉、用户取消都没法立刻停，
 * `state` 会一直悬着；这里组件卸载就自动停。
 */
const WorkbuddyLogin = forwardRef<WorkbuddyLoginHandle, Props>(function WorkbuddyLogin(
  { site, alias, target, plan, onDone, notify, showTrigger = true, onBusy },
  ref,
) {
  const [phase, setPhase] = useState<Phase>({ kind: "idle" });
  const [url, setUrl] = useState("");
  const cancelled = useRef(false);
  const starting = useRef(false);
  // 已经尝试过自动保存的登录会话（state）：失败后不再无限重试，改为展示重试按钮
  const attempted = useRef<string | null>(null);

  useEffect(() => {
    cancelled.current = false;
    return () => {
      cancelled.current = true;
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
      const started = await api.startWorkbuddyLogin(site);
      if (cancelled.current) return;
      setUrl(started.url);
      setPhase({ kind: "waiting", state: started.state, url: started.url });
    } catch (error) {
      if (!cancelled.current) { onBusy?.(false); notify(String(error), "error"); }
    } finally {
      starting.current = false;
    }
  }

  useImperativeHandle(ref, () => ({ start: () => void start() }));

  async function commit(state: string, name: string, email: string) {
    setPhase({ kind: "saving", state });
    try {
      const taskId = await api.commitWorkbuddyLogin({
        site,
        state,
        // 更新已有账号时昵称留空沿用原名，不因重新登录改掉用户起的名字
        alias: clipAlias(alias) || (target ? "" : clipAlias(name) || clipAlias(email) || "主号"),
        target,
        plan,
      });
      if (!cancelled.current) onDone(taskId);
    } catch (error) {
      if (cancelled.current) return;
      const message = String(error);
      setPhase({ kind: "failed", state, name, email, message });
      notify(message, "error");
    }
  }

  // 登录中：每 2 秒问一次，最多 5 分钟（与 state 的有效期对齐）
  useEffect(() => {
    if (phase.kind !== "waiting") return;
    const state = phase.state;
    let stopped = false;
    const deadline = Date.now() + 5 * 60 * 1000;
    let timer = 0;

    async function step() {
      if (stopped || cancelled.current) return;
      if (Date.now() > deadline) {
        setPhase({ kind: "idle" });
        notify("登录超时，请重新点击登录", "error");
        return;
      }
      try {
        const result = await api.pollWorkbuddyLogin(site, state);
        if (stopped || cancelled.current) return;
        if (result.status === "ready") {
          // 登录已完成：直接保存并收尾，用户不用再点一次确认
          if (attempted.current !== state) {
            attempted.current = state;
            void commit(state, result.name, result.email);
          }
          return;
        }
        if (result.status === "failed") {
          setPhase({ kind: "idle" });
          notify(result.reason, "error");
          return;
        }
      } catch (error) {
        // 网络抖动不该打断整个登录：下一轮再试，直到超时
        if (!stopped) console.warn("登录轮询失败", error);
      }
      timer = window.setTimeout(() => void step(), 2000);
    }

    // 立刻问一次：用户可能在别的窗口已经登完了，先探一轮再等间隔。
    void step();
    return () => {
      stopped = true;
      window.clearTimeout(timer);
    };
    // notify / commit 由调用方保证引用稳定；换 state 才是要重开轮询的信号
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [phase, site]);

  if (phase.kind === "saving") {
    return (
      <div className="wb-login wb-login-waiting" role="status">
        <p className="wb-login-title">
          <Loader2 size={16} className="wb-spin" aria-hidden="true" />
          已登录，正在保存账号…
        </p>
      </div>
    );
  }

  if (phase.kind === "failed") {
    return (
      <div className="wb-login wb-login-waiting" role="alert">
        <p className="wb-login-title">已登录，但账号保存失败</p>
        <p className="hint" role="alert">{phase.message}</p>
        <div className="modal-actions">
          <button
            type="button"
            className="btn btn-primary"
            onClick={() => void commit(phase.state, phase.name, phase.email)}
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
          已打开浏览器，请在那里登录
        </p>
        <p className="hint">登录完成后这里会自动保存；没弹出窗口就手动打开：</p>
        <div className="wb-login-url">
          <code title={url}>{url}</code>
          <button
            type="button"
            className="icon-btn"
            title="重新打开"
            aria-label="重新打开登录页"
            onClick={() => void window.open(url, "_blank", "noopener")}
          >
            <ExternalLink size={16} aria-hidden="true" />
          </button>
        </div>
        <div className="modal-actions">
          <button type="button" className="btn btn-ghost" onClick={() => setPhase({ kind: "idle" })}>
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
          {target ? "重新登录并更新" : "登录 WorkBuddy"}
        </button>
      )}
      <div className="create-notice">
        <ShieldCheck size={19} aria-hidden="true" />
        <div><b>在浏览器完成官方登录</b><p className="hint">无需填写令牌。凭据加密保存在本机，到期自动续期。</p></div>
      </div>
    </div>
  );
});

export default WorkbuddyLogin;
