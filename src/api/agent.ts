/**
 * AI 管家（盒仔玥玥）的前后端共用契约：状态名、工具名、计划与结果卡。
 *
 * 只放类型和纯函数，不依赖 Tauri。设计稿（design-prototype/task-flow）用内存实现演示，
 * 真实应用经 Rust 运行时执行，两边都从这里取名字和结构——方案要求「设计稿和真实
 * 客户端使用同一套状态名、工具名和结果卡数据结构」。
 */

/** 玥玥的业务状态。动画由状态驱动，不由随机定时器驱动。 */
export type PetState =
  | "idle" | "notice" | "listening" | "thinking" | "executing" | "speaking"
  | "waitConfirm" | "success" | "concern" | "sleep" | "wake";

/**
 * 状态优先级，高的在前。新状态只有在优先级不低于当前状态时才能抢占；
 * 否则要等当前状态结束（结束事件或最短持续时间）。
 */
export const PET_STATE_PRIORITY: readonly PetState[] = [
  "concern", "waitConfirm", "executing", "thinking", "speaking", "listening", "notice", "success", "wake", "idle",
];

/** 只在 idle 下允许的低频彩蛋，不属于业务状态。 */
export type PetIdleCue = "walk" | "sitToy" | "handSuck" | "roll" | "look";

/** 一次性交互反馈：招呼、告别。 */
export type PetGreeting = "greet" | "bye";

/** 一组动作素材。`loop` 为循环动作；否则播一次，`frames` 含首尾帧。 */
export interface PetClip { sheet: string; frames: number; loop: boolean; }

/** 状态 → 素材。执行、说话、提醒任务卡分别有专门动作，其余用现有素材。 */
export const PET_STATE_CLIP: Record<PetState, PetClip> = {
  idle: { sheet: "idle-loop", frames: 12, loop: true },
  notice: { sheet: "notice-card", frames: 10, loop: false },
  listening: { sheet: "listen", frames: 10, loop: true },
  thinking: { sheet: "think-read", frames: 12, loop: true },
  executing: { sheet: "working-loop", frames: 12, loop: true },
  speaking: { sheet: "talk-loop", frames: 10, loop: true },
  waitConfirm: { sheet: "wait-confirm", frames: 10, loop: true },
  success: { sheet: "celebrate", frames: 12, loop: false },
  concern: { sheet: "concerned", frames: 10, loop: false },
  sleep: { sheet: "sleep", frames: 12, loop: true },
  wake: { sheet: "stretch", frames: 12, loop: false },
};

/** 彩蛋与交互反馈的素材。 */
export const PET_EXTRA_CLIP: Record<PetIdleCue | PetGreeting, PetClip> = {
  walk: { sheet: "walk-loop", frames: 12, loop: true },
  sitToy: { sheet: "sit-toy", frames: 12, loop: false },
  handSuck: { sheet: "hand-suck", frames: 10, loop: false },
  roll: { sheet: "roll-play", frames: 12, loop: false },
  look: { sheet: "look-user", frames: 10, loop: false },
  greet: { sheet: "greet-wave", frames: 10, loop: false },
  bye: { sheet: "bye-wave", frames: 10, loop: false },
};

/** 共享播放时长，避免动作被旧定时器截断。 */
export const PET_CLIP_SECONDS: Record<string, number> = {
  "idle-loop": 5.6, "walk-loop": 1.8, "greet-wave": 2.1, "bye-wave": 2.1,
  listen: 3.2, "think-read": 3.6, "point-guide": 2.5, "wait-confirm": 3.8,
  celebrate: 2.5, concerned: 2.8, sleep: 5.2, stretch: 2.8, "sit-toy": 4,
  "roll-play": 3.2, "hand-suck": 2.6, "talk-loop": 2, "working-loop": 2.8,
  "notice-card": 2.6, "look-user": 2.8,
};

/** 一次性业务动作播完整组素材，再留一小段落定时间。 */
export const PET_STATE_MIN_MS: Partial<Record<PetState, number>> = Object.fromEntries(
  (["notice", "success", "concern", "wake"] as const).map(state =>
    [state, PET_CLIP_SECONDS[PET_STATE_CLIP[state].sheet] * 1000 + 200]),
);

/** 首页角色旁的短状态语。 */
export const PET_STATE_LABEL: Record<PetState, string> = {
  idle: "我在看今天的安排",
  notice: "有一项安排要注意",
  listening: "我在听",
  thinking: "我查一下",
  executing: "正在执行",
  speaking: "我跟你说",
  waitConfirm: "等你确认",
  success: "完成啦",
  concern: "需要你看一下",
  sleep: "休息中 · 点击唤醒",
  wake: "我醒啦",
};

/** 风险等级，决定确认方式：只读直接执行，其余一律先出计划再确认。 */
export type AgentRisk = "readonly" | "reversible" | "write" | "external" | "high";

export interface AgentToolInfo { name: string; risk: AgentRisk; label: string; }

/** 第一批工具。名称稳定、带版本，模型只能从中选择。 */
export const AGENT_TOOLS: readonly AgentToolInfo[] = [
  { name: "task.list", risk: "readonly", label: "任务列表" },
  { name: "task.get", risk: "readonly", label: "任务详情" },
  { name: "run.list", risk: "readonly", label: "执行记录" },
  { name: "app.status", risk: "readonly", label: "应用状态" },
  { name: "cloud.status", risk: "readonly", label: "云端状态" },
  { name: "account.list", risk: "readonly", label: "账号状态" },
  { name: "task.create", risk: "write", label: "创建刷步任务" },
  { name: "task.run", risk: "external", label: "立即执行任务" },
  { name: "task.update", risk: "reversible", label: "修改任务" },
  { name: "task.duplicate", risk: "reversible", label: "复制任务" },
  { name: "task.delete", risk: "high", label: "删除本机任务" },
  { name: "account.set_enabled", risk: "reversible", label: "启停账号" },
  { name: "settings.update", risk: "reversible", label: "修改安全设置" },
  { name: "task.create_checkin", risk: "write", label: "创建签到任务" },
  { name: "site.list_templates", risk: "readonly", label: "签到模板" },
  { name: "site.list_connections", risk: "readonly", label: "站点授权" },
  { name: "task.set_execution_target", risk: "external", label: "切换执行位置" },
  { name: "cloud.sync", risk: "external", label: "同步云端" },
  { name: "cloud.retry_credentials", risk: "external", label: "重试云端凭据" },
  { name: "cloud.trigger", risk: "external", label: "云端立即执行" },
  { name: "task.run_batch", risk: "external", label: "批量立即执行" },
  { name: "credential.check", risk: "readonly", label: "检查站点授权" },
  { name: "credential.reauthorize", risk: "external", label: "重新授权" },
];

/** 字段来源：用户明确说明、现有值、默认值、AI 推断、待确认。 */
export type AgentFieldSource = "user" | "existing" | "default" | "inferred" | "pending";

export interface AgentChange {
  field: string;
  label: string;
  /** 修改现有对象时的原值；新建时为空 */
  before?: string;
  after: string;
  source: AgentFieldSource;
}

/**
 * `task.create` 的参数。账号用别名（账号1）引用，运行时再换成真实 id。
 * `inferred` 列出模型自己推断、用户没有明说的字段名，用来标注字段来源。
 * 字段名与后端的序列化一致（Tauri 只转换顶层参数名，结构体内部按 serde 的名字）。
 */
export interface TaskCreateArgs {
  name: string;
  accountRefs: string[];
  times: string[];
  weekdays: number[];
  /** 不传表示用户没说，按默认随机延迟 */
  jitterMins?: number;
  inferred?: string[];
}

/** `task.run` 的参数：立即执行一项已启用的本机任务。 */
export interface TaskRunArgs {
  taskRef: string;
  /** 生成计划时后端解析出的真实任务 id，供计划卡定位 */
  taskId?: string;
}

/** `task.duplicate` 的参数：复制本机刷步或站点签到任务。 */
export interface TaskDuplicateArgs {
  taskRef: string;
  name?: string;
  taskId?: string;
}

/** `task.update` 的参数：只传需要改的字段，没传的保持原值。 */
export interface TaskUpdateArgs {
  taskRef: string;
  name?: string;
  times?: string[];
  weekdays?: number[];
  jitterMins?: number;
  accountRefs?: string[];
  enabled?: boolean;
  inferred?: string[];
  taskId?: string;
}

/** `task.update` 计划卡展示并提交的完整字段快照。 */
export interface TaskEditValues {
  name: string;
  times: string[];
  weekdays: number[];
  jitterMins: number;
  accountRefs: string[];
  enabled?: boolean;
}

interface AgentPlanBase {
  id: string;
  risk: AgentRisk;
  /** 玥玥理解的目标 */
  goal: string;
  /** 操作对象；新建时为空 */
  target: string;
  location: "本机" | "云端";
  changes: AgentChange[];
  /** 还缺的关键字段 */
  missing: string[];
  /** 后端校验发现的问题；非空时不能执行 */
  issues: string[];
  impact: string;
  confirmationStep?: number;
  /** 更新计划可以编辑的完整字段；创建/执行计划省略 */
  editable?: TaskEditValues;
  /** 计划有效期（Unix 秒）。到点后不能再确认；设计稿和旧版本没有这个字段 */
  expiresAt?: number;
}

export type AgentPlan = AgentPlanBase & (
  | { tool: "task.create"; args: TaskCreateArgs }
  | { tool: "task.run"; args: TaskRunArgs }
  | { tool: "task.update"; args: TaskUpdateArgs }
  | { tool: "task.duplicate" | "task.delete"; args: TaskDuplicateArgs | { taskRef: string; taskId?: string } }
);

export type AgentStepState = "done" | "active" | "pending" | "failed";

export interface AgentStep { key: string; title: string; detail?: string; state: AgentStepState; }

export interface AgentResultRow {
  /** 定位到原页面用的对象 id */
  id?: string;
  /** 有稳定目标时，结果行可直达原页面 */
  action?: AgentResultAction;
  title: string;
  subtitle?: string;
  value?: string;
  tone?: "ok" | "warn" | "danger";
}

export interface AgentResultAction { page: AgentPage; id?: string; }

/** 查询结果卡：紧凑列出真实数据，带读取时间。 */
export interface AgentResultCard {
  tool: string;
  title: string;
  fetchedAt: string;
  rows: AgentResultRow[];
  note?: string;
}

export type AgentMode = "model" | "local";

export type AgentOutcome =
  | "answered" | "need_input" | "awaiting_confirm" | "executing"
  | "success" | "failed" | "uncertain" | "unavailable" | "cancelled";

/** 一轮对话的返回：模式、结果、回复，以及要进时间线的卡片。 */
export interface AgentTurn {
  mode: AgentMode;
  model?: string;
  outcome: AgentOutcome;
  reply?: string;
  results?: AgentResultCard[];
  plan?: AgentPlan;
  progress?: AgentStep[];
  /** 面向用户的说明：为什么降级到本地规则、为什么不可用 */
  notice?: string;
  /** 走云端官方 AI 时带回的今日额度 */
  quota?: AgentQuota;
}

/** 云端官方 AI 服务给这台设备的今日请求额度。 */
export interface AgentQuota {
  /** 每个账号每天的请求上限；0 表示不限 */
  limit: number;
  /** 今天还剩多少次；不限时省略 */
  remaining?: number;
}

/**
 * 一轮对话进行到哪一步。后端在过程中推一次，界面据此更新玥玥的状态；
 * 真正的内容仍以 `send` 的返回为准。
 */
export type AgentProgress = { requestId?: string } & (
  | { step: "thinking" }
  | { step: "reading"; tool: string }
  | { step: "planning" }
  | { step: "executing"; done: number; total: number; label: string }
  | { step: "local" }
  | { step: "fallback"; reason: string }
  /** 模型正在逐段吐出回复文字（流式输出），界面先显示，最终以 send 返回为准 */
  | { step: "delta"; text: string });

/** 后端推送过程事件的频道名，与 `commands::agent_cmds::AGENT_PROGRESS_EVENT` 一致。 */
export const AGENT_PROGRESS_EVENT = "agent-progress";

/** 会话所在的页面，决定带入哪一段上下文。 */
export type AgentPage = "plan" | "accounts" | "logs" | "settings" | "cloud";

/** 配置里的 AI 设置（不含密钥）。与其它配置字段一样用下划线。 */
export interface AgentAiSettings {
  /** `agnes` 或 `custom` */
  preset: string;
  /** OpenAI 兼容接口的基址，如 `https://apihub.agnes-ai.cn/v1` */
  base_url: string;
  model: string;
  /** 是否允许把对话内容、脱敏账号别名和时间表发给模型；关闭后只用本地规则 */
  allow_send: boolean;
  /** `native`（OpenAI tools）或 `json`（写进提示词的计划） */
  tool_mode: "native" | "json";
  timeout_secs: number;
}

/** 设置页提交的修改，只带改动的字段。工具调用形态由连接测试判定，不在这里改。 */
export interface AgentSettingsPatch {
  preset?: string;
  baseUrl?: string;
  model?: string;
  allowSend?: boolean;
  timeoutSecs?: number;
}

/** 模型请求走哪条路：自己的密钥直连、经已连接的云端账号转发，还是都没有 */
export type AgentModelSource = "key" | "cloud" | "none";

/** 云端提供的官方 AI 服务 */
export interface AgentCloudAi {
  model: string;
  /** 每个账号每天能转发的请求次数；0 表示不限 */
  dailyLimit: number;
}

/** 设置页看到的 AI 设置。密钥只以「是否已配置」出现，永不回传。 */
export interface AgentSettingsView {
  preset: string;
  baseUrl: string;
  model: string;
  allowSend: boolean;
  toolMode: "native" | "json";
  timeoutSecs: number;
  hasApiKey: boolean;
  /** 当前实际使用的模型来源 */
  source: AgentModelSource;
  /** 用的是官方服务时才有；其余情况为 null */
  cloud: AgentCloudAi | null;
  /** 当前实际使用的模式 */
  mode: AgentMode;
  /** 使用本地规则的原因；模型可用时为空 */
  reason: string;
}

export interface AgentTestResult {
  ok: boolean;
  latencyMs?: number;
  model?: string;
  /** 这次测试判定的工具调用形态 */
  toolMode?: "native" | "json";
  /** 结果说明，面向用户 */
  message: string;
}

export type AgentRequest = {
  sessionId: string;
  text: string;
  page: AgentPage;
  requestId?: string;
  selection?: { taskId: string; slot?: string; planId?: string } | { runId: string };
}

/** 界面只依赖这个接口：设计稿给内存实现，真实应用走 Tauri。 */
export interface AgentRuntimeClient {
  send(input: AgentRequest): Promise<AgentTurn>;
  /** 让正在跑的这轮在下一个检查点停下；已经读到的结果仍会返回 */
  stop?(sessionId: string): Promise<void>;
  preview(planId: string, args: TaskCreateArgs | TaskUpdateArgs): Promise<AgentPlan>;
  /** 执行已确认的计划；`onProgress` 在每一步状态变化时收到当前步骤（真实运行时在结束时补齐） */
  confirm(planId: string, onProgress?: (steps: AgentStep[]) => void, tool?: string): Promise<AgentTurn>;
  cancel(planId: string): Promise<void>;
  /** 订阅后端推送的过程事件（可选）；返回取消订阅函数 */
  subscribe?(listener: (progress: AgentProgress) => void): () => void;
}
