import { forwardRef, useEffect, useImperativeHandle, useRef, useState } from "react";
import { Loader2, LogIn, ShieldCheck } from "lucide-react";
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

export interface XingchiLoginHandle {
  /** 由底部主按钮触发：打开授权窗口并开始等待登录结果 */
  start: () => void;
}

type Phase =
  | { kind: "idle" }
  | { kind: "waiting"; state: string }
  | { kind: "saving"; state: string }
  | { kind: "failed"; state: string; login: string; message: string };

/** 账号昵称上限与后端 `display_name` 校验保持一致（24 字） */
function clipAlias(value: string): string {
  return Array.from(value.trim()).slice(0, 24).join("");
}

/**
 * 星驰授权面板。
 *
 * 星驰登录挂着人机验证，服务端没有纯 HTTP 登录的路，但它的续期令牌可以一直
 * 滚动续期。所以只要用户登录一次：应用打开一个隔离的有头授权窗口，用户在窗口里
 * 正常登录，程序自己读取登录结果、续期验活、保存凭据并建好任务 —— 不用用户去
 * 开发者工具里翻 `refresh_token`。
 *
 * 轮询在前端做：组件卸载或取消时能立刻停掉，不在后端留定时器。
 */
const XingchiLogin = forwardRef<XingchiLoginHandle, Props>(function XingchiLogin(
  { alias, target, plan, onDone, notify, showTrigger = true, onBusy },
  ref,
) {
  const [phase, setPhase] = useState<Phase>({ kind: "idle" });
  const cancelled = useRef(false);
  const starting = useRef(false);
  const attempted = useRef<string | null>(null);
  const waiting = useRef<string | null>(null);

  useEffect(() => {
    cancelled.current = false;
    return () => {
      cancelled.current = true;
      // 窗口还没关就离开页面：让后端把授权窗口一并收掉，不留一个带着登录态的浏览器
      if (waiting.current) {
        waiting.current = null;
        void api.cancelXingchiLogin().catch(() => {});
      }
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
      const started = await api.startXingchiLogin();
      if (cancelled.current) return;
      waiting.current = started.state;
      setPhase({ kind: "waiting", state: started.state });
    } catch (error) {
      if (!cancelled.current) { onBusy?.(false); notify(String(error), "error"); }
    } finally {
      starting.current = false;
    }
  }

  useImperativeHandle(ref, () => ({ start: () => void start() }));

  async function cancel() {
    waiting.current = null;
    setPhase({ kind: "idle" });
    await api.cancelXingchiLogin().catch(() => {});
  }

  async function commit(state: string, login: string) {
    setPhase({ kind: "saving", state });
    try {
      const taskId = await api.commitXingchiLogin({
        state,
        // 更新已有账号时昵称留空沿用原名，不因重新登录改掉用户起的名字
        alias: clipAlias(alias) || (target ? "" : clipAlias(login) || "主号"),
        target,
        plan,
      });
      waiting.current = null;
      if (!cancelled.current) onDone(taskId);
    } catch (error) {
      if (cancelled.current) return;
      const message = String(error);
      setPhase({ kind: "failed", state, login, message });
      notify(message, "error");
    }
  }

  // 等待登录：每 2 秒问一次，最多 5 分钟（与后端等待期限对齐）
  useEffect(() => {
    if (phase.kind !== "waiting") return;
    const state = phase.state;
    let stopped = false;
    const deadline = Date.now() + 5 * 60 * 1000;
    let timer = 0;

    async function step() {
      if (stopped || cancelled.current) return;
      if (Date.now() > deadline) {
        waiting.current = null;
        setPhase({ kind: "idle" });
        void api.cancelXingchiLogin().catch(() => {});
        notify("登录超时，请重新点击登录", "error");
        return;
      }
      try {
        const result = await api.pollXingchiLogin(state);
        if (stopped || cancelled.current) return;
        if (result.status === "ready") {
          // 登录已完成：直接保存并收尾，用户不用再点一次确认
          if (attempted.current !== state) {
            attempted.current = state;
            void commit(state, result.login);
          }
          return;
        }
        if (result.status === "failed") {
          waiting.current = null;
          setPhase({ kind: "idle" });
          notify(result.reason, "error");
          return;
        }
      } catch (error) {
        // 网络抖动不该打断整个登录：下一轮再试，直到超时
        if (!stopped) console.warn("星驰登录轮询失败", error);
      }
      timer = window.setTimeout(() => void step(), 2000);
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
          已打开授权窗口，请在那里登录星驰
        </p>
        <p className="hint">登录完成后这里会自动保存并关闭窗口；请先完成窗口中的人机验证。</p>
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
          {target ? "重新登录并更新" : "登录星驰"}
        </button>
      )}
      <div className="create-notice">
        <ShieldCheck size={19} aria-hidden="true" />
        <div><b>在应用授权窗口登录星驰</b><p className="hint">按提示完成人机验证。凭据加密保存在本机，到期自动续期。</p></div>
      </div>
    </div>
  );
});

export default XingchiLogin;
