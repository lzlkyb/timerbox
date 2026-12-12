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
            </>
          )}
    </>
  );
}
