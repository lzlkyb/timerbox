import { listen } from "@tauri-apps/api/event";
import { api } from "../api";
import { AGENT_PROGRESS_EVENT, type AgentProgress, type AgentRuntimeClient, type AgentStep } from "../api/agent";

/**
 * 确认执行时先展示的步骤骨架：后端在这一轮结束时才返回每一步的真实结果，
 * 期间先用和它一致的四个阶段让用户看到进度，返回后以 `turn.progress` 为准。
 */
function pendingSteps(tool?: string): AgentStep[] {
  if (tool === "task.run") {
    return [
      { key: "read", title: "读取任务配置与执行权限", detail: "已读取当前工作区", state: "done" },
      { key: "validate", title: "通过字段和调度校验", detail: "账号与执行位置可用", state: "done" },
      { key: "run", title: "本机执行一次", detail: "正在运行，请稍候", state: "active" },
      { key: "verify", title: "重新读取并核对结果", detail: "等待执行返回", state: "pending" },
    ];
  }
  if (tool === "task.update") {
    return [
      { key: "read", title: "读取任务当前设置", detail: "已读取", state: "done" },
      { key: "validate", title: "通过业务校验", detail: "时间表与执行位置可用", state: "done" },
      { key: "save", title: "保存修改", detail: "正在写入本机任务计划", state: "active" },
      { key: "verify", title: "重新读取并核对", detail: "确认新设置已生效", state: "pending" },
    ];
  }
  return [
    { key: "read", title: "读取任务配置与账号", detail: "已读取当前配置", state: "done" },
    { key: "validate", title: "通过字段和调度校验", detail: "账号与执行位置可用", state: "done" },
    { key: "save", title: "保存任务", detail: "正在写入本机任务计划", state: "active" },
    { key: "verify", title: "重新读取并核对结果", state: "pending" },
  ];
}

/**
 * 正式应用的 AI 管家运行时：把会话面板的调用接到 Tauri 命令上，并订阅后端推送的过程事件。
 * 设计稿（design-prototype/task-flow）用内存实现，接口与这里一致。
 */
export function createAgentRuntime(): AgentRuntimeClient {
  return {
    send: (input) => api.agentSend(input),
    stop: (sessionId) => api.agentStop(sessionId),
    preview: (planId, args) => api.agentPreview(planId, args),
    async confirm(planId, onProgress, tool) {
      onProgress?.(pendingSteps(tool));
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
