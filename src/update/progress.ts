/**
 * 更新进度相关的纯函数。
 *
 * 从 `UpdatePanel` 里搬出来的：组件只管「怎么摆」，读数怎么算放这里，
 * 免得「剩余时间」这类算式埋在 JSX 里既测不到也读不懂。
 */

/**
 * 判定「等不到进度」的静默时长。
 *
 * 后端约 250ms 一个进度事件，1.5 秒 ≈ 连续 6 个窗口没来。这时速度读数还停在
 * 最后一个值上，界面看起来像「在下载但一直不动」—— 必须换一句「等待响应」。
 */
export const STALL_MS = 1500;

/** 字节数转人读格式。`total` 未知时不显示，避免出现 "0 / 0 B"。 */
export function humanSize(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(0)} KB`;
  return `${(n / 1024 / 1024).toFixed(1)} MB`;
}

/** 速度转人读格式。低于 1KB/s 视为还没开始（首字节都没到）。 */
export function humanSpeed(bytesPerSec: number): string {
  if (!Number.isFinite(bytesPerSec) || bytesPerSec < 1024) return "";
  if (bytesPerSec < 1024 * 1024) return `${(bytesPerSec / 1024).toFixed(0)} KB/s`;
  return `${(bytesPerSec / 1024 / 1024).toFixed(2)} MB/s`;
}

/**
 * 剩余时间。两个前提缺一不可：总量已知、速率有效。
 *
 * 速率门槛与 [`humanSpeed`] 一致（1KB/s）：低于它算出来的「剩余 3 小时」既不准，
 * 也会和旁边那个空着的速度位自相矛盾。`downloaded > total` 时按已到量算，
 * 免得算出负数。
 */
export function etaLabel(total: number, downloaded: number, bytesPerSec: number): string | null {
  if (total <= 0 || !Number.isFinite(bytesPerSec) || bytesPerSec < 1024) return null;
  const remain = (total - Math.min(downloaded, total)) / bytesPerSec;
  if (!Number.isFinite(remain) || remain < 0) return null;
  if (remain < 3) return "即将完成";
  const sec = Math.round(remain);
  if (sec < 60) return `剩余 ${sec} 秒`;
  const min = Math.floor(sec / 60);
  return `剩余 ${min} 分 ${sec % 60} 秒`;
}

/** 上次检查的展示文案。`null` = 本次进程内没查过。 */
export function formatCheckedAt(time: number | null): string {
  if (!time) return "尚未检查";
  const d = new Date(time);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `上次检查 ${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}
