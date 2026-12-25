/**
 * 玥玥分层站姿的视线、眼部叠层与整身序列选择（纯函数，方便独立测试）。
 *
 * 约定：
 * - eyes-look.png 4 帧：0 居中 / 1 向右看 / 2 向左看 / 3 居中（均为眼窝内核实心替换，无重影）。
 * - eyes-blink.png 6 帧：0 开 / 1 半月半闭 / 2 闭 / 3 闭 / 4 半月半闭 / 5 开（双眼对称，非单眼 wink）。
 */

export type GazeDirection = 0 | 1 | 2;

/** 鼠标在角色左右时往对应方向看；正前方窄死区内正视用户，手抖不来回切。 */
export function gazeFromPointer(clientX: number, left: number, width: number): GazeDirection {
  if (!(width > 0)) return 0;
  // body-base 面部中线约在 256 画布的 x=120
  const faceCenter = left + width * (120 / 256);
  const deadZone = width * 0.06;
  if (Math.abs(clientX - faceCenter) <= deadZone) return 0;
  return clientX > faceCenter ? 1 : 2;
}

/**
 * 带迟滞的视线方向：进入两侧需越过较宽外门槛（±8% 画宽），回正视只需回到内门槛（±3%）内。
 * 避免鼠标在脸中线附近轻微抖动时眼球在「左看→正视→左看」之间反复横跳。
 */
export function nextGazeDirection(previous: GazeDirection, clientX: number, left: number, width: number): GazeDirection {
  if (!(width > 0)) return 0;
  const dx = clientX - (left + width * (120 / 256));
  const outer = width * 0.08;
  const inner = width * 0.03;
  if (previous === 1) return dx < -outer ? 2 : dx < inner ? 0 : 1;
  if (previous === 2) return dx > outer ? 1 : dx > -inner ? 0 : 2;
  return dx > outer ? 1 : dx < -outer ? 2 : 0;
}

export interface SequenceSpec {
  sheet: string;
  loop?: boolean;
  frames: number;
  seq: number[];
  delays: number[];
}

const WAVE_SEQ = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];
const WAVE_DELAYS = [125, 160, 140, 180, 180, 150, 260, 150, 125, 105];
const CHEER_SEQ = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
const CHEER_DELAYS = [110, 110, 110, 120, 130, 120, 120, 130, 130, 120, 120, 120];

/** 哪些动作播完整整身精灵图、用哪张图：摸头/谢谢/成功是开心庆祝，不再误用告别挥手。 */
export function sequenceSpec(act: string): SequenceSpec | null {
  if (act === "guide") return { sheet: "point-guide", frames: 10, seq: WAVE_SEQ, delays: Array(10).fill(250) };
  if (act === "executing") return { sheet: "working-loop", frames: 12, seq: CHEER_SEQ, delays: Array(12).fill(230), loop: true };
  if (act === "concern") return { sheet: "concerned", frames: 10, seq: WAVE_SEQ, delays: Array(10).fill(280) };
  if (act === "greet") return { sheet: "greet-wave", frames: 10, seq: WAVE_SEQ, delays: WAVE_DELAYS };
  if (act === "bye") return { sheet: "bye-wave", frames: 10, seq: WAVE_SEQ, delays: WAVE_DELAYS };
  // 被靠近/彩蛋触发「看你一眼」：播原生抬头亮眼微笑序列（结尾停在微笑帧直到 cue 结束），不再静态头加瞳孔漂移
  if (act === "look") return { sheet: "look-user", frames: 10, seq: WAVE_SEQ, delays: [220, 160, 150, 150, 160, 170, 190, 220, 260, 320] };
  if (act === "pat" || act === "success" || act === "thanks") {
    return { sheet: "celebrate", frames: 12, seq: CHEER_SEQ, delays: CHEER_DELAYS };
  }
  return null;
}

export type EyeOverlay = { kind: "gaze"; index: number } | { kind: "blink"; index: number } | null;

/**
 * 叠层选择：只有一层眼睛叠在站姿底图上，且永远实心替换，不会两层互盖或拽回居中：
 * - 整身序列、歪头整身帧、静止态由 hidden 直接不盖眼部层；
 * - 睡眠/全闭眼（lid=2）始终用闭眼帧（帧 2）；
 * - 正在看向两侧（gaze 1/2）时保持视线方向，不被 45ms 的居中半闭眼打断成「看一侧→看正前→看一侧」；
 * - 其余半闭（lid=1）用半月半闭帧（帧 1）；睁眼且无视线方向时不盖层，直接用底图原眼。
 */
export function pickEyeOverlay(opts: { lid: number; gaze: GazeDirection; sleeping: boolean; hidden: boolean }): EyeOverlay {
  if (opts.hidden) return null;
  if (opts.sleeping || opts.lid === 2) return { kind: "blink", index: 2 };
  if (opts.gaze === 1 || opts.gaze === 2) return { kind: "gaze", index: opts.gaze };
  if (opts.lid === 1) return { kind: "blink", index: 1 };
  return null;
}
