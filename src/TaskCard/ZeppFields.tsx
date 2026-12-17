import type { Schedule, TaskPatch, TaskSpec } from "../api";
import { JITTER_LIMIT, STEP_LIMIT } from "../normalize";

function readNumber(raw: string, fallback: number): number {
  // Number("") 是 0 而不是 NaN，直接判断会让「清空输入框」变成「设为 0」
  if (raw.trim() === "") return fallback;
  const v = Number(raw);
  return Number.isFinite(v) ? v : fallback;
}

type ZeppSpec = Extract<TaskSpec, { kind: "zepp-step" }>;

interface Props {
  spec: ZeppSpec;
  schedule: Schedule;
  onChange: (patch: TaskPatch) => void;
  onChangeSchedule: (patch: Partial<Schedule>) => void;
  onCommit: () => void;
}

/** 刷步任务专属的写入参数：抖动、回读校验、步数区间。 */
export default function ZeppFields({
  spec,
  schedule,
  onChange,
  onChangeSchedule,
  onCommit,
}: Props) {
  return (
    <>
          {spec.kind === "zepp-step" && (
            <div className="field-grid">
              <label className="field">
                <span>定时抖动（分钟，0=准点）</span>
                <input
                  type="number"
                  min={0}
                  max={JITTER_LIMIT}
                  value={schedule.jitter_mins}
                  onBlur={onCommit}
                  onChange={(e) =>
                    onChangeSchedule({
                      jitter_mins: readNumber(
                        e.target.value,
                        schedule.jitter_mins
                      ),
                    })
                  }
                />
              </label>

              <div className="field">
                <span>自动绑定测试设备</span>
                <div className="toggle-row">
                  <label className="switch">
                    <input
                      type="checkbox"
                      role="switch"
                      aria-label="自动绑定测试设备"
                      checked={spec.auto_bind ?? true}
                      onChange={(e) => {
                        onChange({ auto_bind: e.target.checked });
                        onCommit();
                      }}
                    />
                    <span className="track" />
                  </label>
                  <span className="muted">{(spec.auto_bind ?? true) ? "已开启" : "已关闭"}</span>
                </div>
              </div>

              <div className="field">
                <span>写入后回读校验</span>
                <div className="toggle-row">
                  <label className="switch">
                    <input
                      type="checkbox"
                      role="switch"
                      aria-label="写入后回读校验"
                      checked={spec.verify}
                      onChange={(e) => {
                        onChange({ verify: e.target.checked });
                        onCommit();
                      }}
                    />
                    <span className="track" />
                  </label>
                  <span className="muted">{spec.verify ? "已开启" : "已关闭"}</span>
                </div>
              </div>
            </div>
          )}

          {spec.kind === "zepp-step" && (
            <>
              <div className="field-grid">
                <label className="field">
                  <span>最小步数</span>
                  <input
                    type="number"
                    min={0}
                    max={STEP_LIMIT}
                    value={spec.min_step}
                    onBlur={onCommit}
                    onChange={(e) =>
                      onChange({
                        min_step: readNumber(e.target.value, spec.min_step),
                      })
                    }
                  />
                </label>
                <label className="field">
                  <span>最大步数</span>
                  <input
                    type="number"
                    min={0}
                    max={STEP_LIMIT}
                    value={spec.max_step}
                    onBlur={onCommit}
                    onChange={(e) =>
                      onChange({
                        max_step: readNumber(e.target.value, spec.max_step),
                      })
                    }
                  />
                </label>
              </div>

              <p className="hint">
                步数区间按执行时间折算，22:00 后使用完整区间。
              </p>
              <p className="hint">
                从未绑定过设备的账号，第一次刷步会自动绑定一个虚拟测试设备（小米手环 2），否则微信运动不会同步。关闭后这类账号只会报「未绑定任何设备」。
              </p>
              <p className="hint">
                微信运动要生效还需在 Zepp Life App 完成两步：用 Zepp Life 账号登录（不是小米账号），再到「我的 → 第三方接入」绑定微信。
              </p>
            </>
          )}
    </>
  );
}
