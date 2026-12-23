import { listen } from "@tauri-apps/api/event";
import { api } from "../api";
import { AGENT_PROGRESS_EVENT, type AgentProgress, type AgentRuntimeClient } from "../api/agent";

/**
 * 正式应用的 AI 管家运行时：把会话面板的调用接到 Tauri 命令上，并订阅后端推送的过程事件。
 * 设计稿（design-prototype/task-flow）用内存实现，接口与这里一致。
 */
export function createAgentRuntime(): AgentRuntimeClient {
  return {
    send: (input) => api.agentSend(input),
    stop: (sessionId) => api.agentStop(sessionId),
    preview: (planId, args) => api.agentPreview(planId, args),
    async confirm(planId, onProgress) {
      const turn = await api.agentConfirm(planId);
      if (turn.progress?.length) onProgress?.(turn.progress);
      return turn;
    },
    cancel: (planId) => api.agentCancel(planId),
    subscribe(listener) {
      let disposed = false;
      let unlisten: (() => void) | null = null;
      void listen<AgentProgress>(AGENT_PROGRESS_EVENT, (event) => {
        if (!disposed) listener(event.payload);
      }).then((off) => {
        if (disposed) off();
        else unlisten = off;
      }).catch(() => {
        // 没有事件通道（例如非 Tauri 环境）时只是收不到过程提示，不影响对话本身
      });
      return () => {
        disposed = true;
        unlisten?.();
        unlisten = null;
      };
    },
  };
}
