import type { Schedule, TaskPatch, TaskSpec } from "../api";
import { STEP_LIMIT } from "../normalize";
import NumberField from "../NumberField";
import RandomDelay from "../RandomDelay";

type ZeppSpec = Extract<TaskSpec, { kind: "zepp-step" }>;

interface Props {
  spec: ZeppSpec;
  schedule: Schedule;
  onChange: (patch: TaskPatch) => void;
  onChangeSchedule: (patch: Partial<Schedule>) => void;
  onCommit: () => void;
}

/** 刷步任务专属的写入参数：随机延迟、回读校验、步数区间。 */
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
              <div className="field">
                <span>随机延迟</span>
                <RandomDelay
                  value={schedule.jitter_mins}
                  onChange={(jitter_mins) => onChangeSchedule({ jitter_mins })}
                  onBlur={onCommit}
                />
              </div>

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
                <div className="field">
                  <span>最小步数</span>
                  <NumberField
                    label="最小步数"
                    unit="步"
                    min={0}
                    max={STEP_LIMIT}
                    value={spec.min_step}
                    onChange={(min_step) => onChange({ min_step })}
                    onBlur={onCommit}
                  />
                </div>
                <div className="field">
                  <span>最大步数</span>
                  <NumberField
                    label="最大步数"
                    unit="步"
                    min={0}
                    max={STEP_LIMIT}
                    value={spec.max_step}
                    onChange={(max_step) => onChange({ max_step })}
                    onBlur={onCommit}
                  />
                </div>
              </div>

              <p className="hint">
                范围 0–{STEP_LIMIT} 步，最小值不能大于最大值。步数区间按执行时间折算，22:00 后使用完整区间。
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
