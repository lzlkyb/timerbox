import { useEffect, useRef, useState } from "react";
import { CheckCircle2, ExternalLink, Loader2, LogIn } from "lucide-react";
import { api } from "../../api";
import type { TaskCreatePlan } from "./TaskCreateModal";

interface Props {
  site: "workbuddy" | "workbuddy-ai";
  /** 昵称；登录成功后用来建任务或更新授权 */
  alias: string;
  /** 已存在的账号任务 id，登录流程里表示「换授权」 */
  target?: string;
  /** 新建任务时用户填的名称与执行时点；更新授权时不传（保留原计划） */
  plan?: TaskCreatePlan;
  /** 登录成功、凭据已落盘 */
  onDone: (taskId: string) => void;
  notify: (message: string, level?: "info" | "error") => void;
}

type Phase =
  | { kind: "idle" }
  | { kind: "waiting"; state: string; url: string }
  | { kind: "ready"; state: string; name: string; email: string }
  | { kind: "saving"; state: string };

/**
 * WorkBuddy 登录面板。
 *
 * 用户不该去浏览器里翻访问令牌 —— 这里复刻官方桌面端的做法：申请会话、打开系统
 * 浏览器、后台轮询。用户全程只输自己的账号密码，看不到任何令牌。
 *
 * 轮询在前端做而不是后端：后端一旦起定时器，窗口关掉、用户取消都没法立刻停，
 * `state` 会一直悬着；这里组件卸载就自动停。
 */
export default function WorkbuddyLogin({ site, alias, target, plan, onDone, notify }: Props) {
  const [phase, setPhase] = useState<Phase>({ kind: "idle" });
  const [url, setUrl] = useState("");
  const cancelled = useRef(false);

  useEffect(() => {
    cancelled.current = false;
    return () => {
      cancelled.current = true;
    };
  }, []);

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
          setPhase({ kind: "ready", state, name: result.name, email: result.email });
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
    // notify 由调用方保证引用稳定；换 state 才是要重开轮询的信号
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [phase, site]);

  async function start() {
    try {
      const started = await api.startWorkbuddyLogin(site);
      setUrl(started.url);
      setPhase({ kind: "waiting", state: started.state, url: started.url });
    } catch (error) {
      notify(String(error), "error");
    }
  }

  async function commit() {
    if (phase.kind !== "ready") return;
    const state = phase.state;
    setPhase({ kind: "saving", state });
    try {
      const taskId = await api.commitWorkbuddyLogin({
        site,
        state,
        alias: alias.trim() || phase.name || phase.email || "主号",
        target,
        plan,
      });
      onDone(taskId);
    } catch (error) {
      setPhase({ kind: "ready", state, name: phase.name, email: phase.email });
      notify(String(error), "error");
    }
  }

  if (phase.kind === "ready" || phase.kind === "saving") {
    const saving = phase.kind === "saving";
    return (
      <div className="wb-login wb-login-done" role="status">
        <p className="wb-login-title">
          <CheckCircle2 size={16} aria-hidden="true" />
          已登录{phase.kind === "ready" ? `：${phase.name || phase.email}` : ""}
        </p>
        <div className="modal-actions">
          <button type="button" className="btn btn-primary" onClick={() => void commit()} disabled={saving}>
            {saving ? "保存中…" : target ? "更新这个账号" : "保存账号"}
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
        <p className="hint">登录完成后这里会自动继续；没弹出窗口就手动打开：</p>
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
      <button type="button" className="btn btn-primary wb-login-btn" onClick={() => void start()}>
        <LogIn size={16} aria-hidden="true" />
        登录 WorkBuddy
      </button>
      <p className="hint">
        用你自己的 WorkBuddy 账号在浏览器里登录一次即可，不需要填写访问令牌。
        令牌只保存在本机系统凭据库，到期会自动续期。
      </p>
    </div>
  );
}
