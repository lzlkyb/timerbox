import type { AgentPlan, AgentPage, AgentRuntimeClient, AgentStep, AgentTurn } from "../api/agent";

/**
 * 会话面板和计划卡认的运行时形状。
 *
 * 正式应用传 `AgentRuntimeClient`（Tauri 命令 + 过程事件）；设计稿的内存运行时
 * 也实现了 task.run、task.update 等写操作的演示，计划卡只依赖这里的最小形状。
 */
export type PlanLike = Omit<AgentPlan, "tool" | "args"> & { tool: string; args: unknown };
export type TurnLike = Omit<AgentTurn, "plan"> & { plan?: PlanLike };

export interface RuntimeLike {
  send(input: { sessionId: string; text: string; page: AgentPage }): Promise<TurnLike>;
  stop?: AgentRuntimeClient["stop"];
  preview: (planId: string, args: Parameters<AgentRuntimeClient["preview"]>[1]) => Promise<PlanLike>;
  confirm: (planId: string, onProgress?: (steps: AgentStep[]) => void, tool?: string) => Promise<TurnLike>;
  cancel: AgentRuntimeClient["cancel"];
  subscribe?: AgentRuntimeClient["subscribe"];
}
