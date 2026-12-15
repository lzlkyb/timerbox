import type { TaskKind, UpdateState } from "./types";

export function maskUser(user: string): string {
  const chars = Array.from(user);
  if (chars.length <= 5) return "***";
  return `${chars.slice(0, 3).join("")}***${chars.slice(-4).join("")}`;
}

/** 任务类型 -> 展示名 */
export const KIND_LABEL: Record<TaskKind, string> = {
  "zepp-step": "刷步",
  "site-checkin": "站点签到",
  "daily-checkin": "后台自动签到",
  "manual-checkin": "人工签到提醒",
};
// ---------- 更新 ----------


/** 错误分类码 → 给用户看的说明。 */
export function updateErrorHint(kind: string | null): string {
  switch (kind) {
    case "timeout":
      return "连接超时，请检查网络后重试";
    case "network":
      return "网络不可达，请检查网络或代理设置";
    case "http":
      return "更新服务器返回异常，请稍后重试或打开发布页手动下载";
    case "manifest":
      return "更新清单格式异常，可能是发布侧配置问题";
    case "up-to-date":
      return "那个版本已经不再提供，当前安装的就是最新版本";
    case "stale":
      return "更新包或最低版本要求已变化，请重新检查并确认。";
    case "signature":
      return "更新包签名校验失败，已阻止安装";
    case "config":
      return "更新源未配置，请检查安装包是否完整";
    case "unsupported":
      return "当前系统或架构不在支持范围";
    case "package_size":
      return "更新包大小异常，请稍后重试或手动下载";
    case "download":
      return "下载失败，可重试";
    case "install":
      return "安装器启动失败，已保留安装包，请重试或打开发布页手动安装";
    default:
      return "更新失败，请稍后重试";
  }
}

/** 下载进度百分比；总量未知时返回 null（界面显示不确定进度条）。 */
export function progressPercent(s: UpdateState): number | null {
  if (s.total <= 0) return null;
  return Math.min(100, Math.round((s.downloaded / s.total) * 100));
}

// ---------- 安装前的忙碌判定 ----------

/** 后端 `BusyKind`：安装被什么挡住了。 */
export type BusyKind = "zepp" | "checkin" | "bind" | "other";

export interface Busy {
  kind: BusyKind;
  /** 任务名；绑定时是「某站点 账号绑定」 */
  task: string;
}

const BUSY_KINDS: readonly BusyKind[] = ["zepp", "checkin", "bind", "other"];

/**
 * 解析后端的忙碌标记 `BUSY:分类:名称`。不是这个格式返回 null。
 * 分类决定「仍要更新」的后果说明，所以不能只截出名称。
 */
export function parseBusy(message: unknown): Busy | null {
  // Tauri 的命令错误是一串文字；别处抛的可能是 Error
  const text = message instanceof Error ? message.message : String(message ?? "");
  const match = /^BUSY:([a-z]+):(.+)$/.exec(text.trim());
  if (!match) return null;
  const kind = BUSY_KINDS.find((k) => k === match[1]) ?? "other";
  return { kind, task: match[2] };
}

/** 忙碌提示：在跑什么，现在安装会怎样。后果按分类说，不笼统成「中断任务」。 */
export function busyWarning(busy: Busy): { title: string; consequence: string } {
  const name = `「${busy.task}」`;
  switch (busy.kind) {
    case "zepp":
      return {
        title: `正在执行${name}`,
        consequence: "现在安装会中断这次刷步，云端步数可能只写了一半，而且不会再回读确认。",
      };
    case "checkin":
      return {
        title: `正在执行${name}`,
        consequence:
          "现在安装会让这次签到停在半截：可能已经提交，却来不及回查，结果会记成「待核实」，需要你去站点核对。",
      };
    case "bind":
      return {
        title: `正在进行${name}`,
        consequence: "现在安装会关掉登录窗口，这次绑定不会保存，需要重新登录一次。",
      };
    default:
      return {
        title: `正在执行${name}`,
        consequence: "现在安装会中断这次执行。",
      };
  }
}
