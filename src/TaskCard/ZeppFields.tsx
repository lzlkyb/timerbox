import { useEffect, useState } from "react";
import { ChevronDown } from "lucide-react";
import type { Schedule, TaskPatch, TaskSpec, ZeppDeviceView } from "../api";
import { api } from "../api";
import { MAX_INC_STEP, MAX_STEP_LIMIT, STEP_MODES as MODES, stepModeHint, stepModeLabel, stepSettingsOf, type StepMode, type StepSettings } from "../zeppPlan";
import { STEP_PRESETS, ensureSegments, matchPreset, segmentsValid, stepErrors, stepWarnings } from "../zeppPresets";
import NumberField from "../NumberField";
import RandomDelay from "../RandomDelay";
import StepSegments from "./StepSegments";
import StepPreview from "./StepPreview";

const STEP_LIMIT = MAX_STEP_LIMIT;

type ZeppSpec = Extract<TaskSpec, { kind: "zepp-step" }>;

interface Props {
  spec: ZeppSpec;
  schedule: Schedule;
  taskId?: string;
  /** 今天已知的当前步数（最近一次成功回执里读到的），未知不传 */
  current?: number | null;
  onChange: (patch: TaskPatch) => void;
  onChangeSchedule?: (patch: Partial<Schedule>) => void;
  onCommit: () => void;
}

export function stepModePatch(s: StepSettings, next: StepMode) {
  const p: Partial<StepSettings> = { step_mode: next };
  if (next === "segments" && !segmentsValid(s.segments)) p.segments = ensureSegments(s.segments);
  if (next === "fixed" && s.fixed_step <= 0) p.fixed_step = s.max_step > 0 ? s.max_step : 20000;
  if (next === "incremental") p.verify = true;
  return p;
}

/** 高级折叠区里的分组标题 */
function Group({ title, open, onToggle, children }: { title: string; open: boolean; onToggle: () => void; children: React.ReactNode }) {
  return (
    <section className={"step-group" + (open ? " is-open" : "")}>
      <button type="button" className="step-group-head" aria-expanded={open} onClick={onToggle}>
        <ChevronDown size={15} aria-hidden="true" />
        <span>{title}</span>
      </button>
      {open && <div className="step-group-body">{children}</div>}
    </section>
  );
}

/**
 * 刷步任务专属设置：小白只看到「模式 + 核心数字 + 预设」，其余折叠进高级，实时预览下次预计步数。
 * 预设直接写入字段，不新增概念；切换模式只改 `step_mode`，其它模式的字段保留着。
 */
export default function ZeppFields({
  spec,
  schedule,
  taskId,
  current,
  onChange,
  onChangeSchedule,
  onCommit,
}: Props) {
  const s = stepSettingsOf(spec as unknown as Record<string, unknown>);
  const mode = s.step_mode;
  const errors = stepErrors(s);
  const warnings = stepWarnings(s);
  const activePreset = matchPreset(s);
  const [advanced, setAdvanced] = useState<Record<string, boolean>>({});
  const toggle = (k: string) => setAdvanced((a) => ({ ...a, [k]: !a[k] }));
  const open = (k: string) => Boolean(advanced[k]);

  function patch(next: Partial<StepSettings>) {
    onChange(next as TaskPatch);
    onCommit();
  }

  function applyPreset(id: string) {
    const p = STEP_PRESETS.find((x) => x.id === id);
    if (p) patch({ ...p.patch });
  }

  const isIncremental = mode === "incremental";
  const isRange = mode === "range";
  const isSegments = mode === "segments";
  const isFixed = mode === "fixed";
  // 折算参数只在区间模式有意义；「不折算」用 floor=100 表示
  const noRamp = s.ramp_floor_pct >= 100;

  return (
    <div className="zepp-fields">
      {/* 新建弹窗在折叠区外提供预设和随机延迟，避免出现两个编辑入口。 */}
      {taskId && <div className="field">
        <span className="step-preset-label">一键套用（推荐先选一个，再按需微调）</span>
        <div className="step-presets" role="group" aria-label="刷步预设">
          {STEP_PRESETS.map((p) => (
            <button
              key={p.id}
              type="button"
              className="step-preset"
              aria-pressed={activePreset === p.id}
              title={p.desc}
              onClick={() => applyPreset(p.id)}
            >
              <strong>{p.label}</strong>
              <small>{p.desc}</small>
            </button>
          ))}
        </div>
      </div>}

      <div className="field">
        <span>目标方式</span>
        <div className="step-modes" role="radiogroup" aria-label="目标方式">
          {MODES.map((m) => (
            <label key={m} className="step-mode-option">
              <input
                type="radio"
                name={`step-mode-${taskId ?? "new"}`}
                value={m}
                checked={mode === m}
                onChange={() => patch(stepModePatch(s, m))}
              />
              <span>
                <strong>{stepModeLabel(m)}</strong>
                <small>{stepModeHint(m)}</small>
              </span>
            </label>
          ))}
        </div>
      </div>

      {isRange && (
        <>
          <div className="field-grid">
            <div className="field">
              <span>最少步数</span>
              <NumberField
                label="最少步数" unit="步" min={0} max={STEP_LIMIT}
                value={s.min_step} onChange={(min_step) => patch({ min_step })} onBlur={onCommit}
              />
            </div>
            <div className="field">
              <span>最多步数</span>
              <NumberField
                label="最多步数" unit="步" min={0} max={STEP_LIMIT}
                value={s.max_step} onChange={(max_step) => patch({ max_step })} onBlur={onCommit}
              />
            </div>
          </div>
          <p className="hint">
            每次在最少–最多之间随机写一个值；默认按时刻从 60% 起步、到 22:00 用完整区间（可在下方「高级」里改）。
          </p>
        </>
      )}

      {isFixed && (
        <div className="field">
          <span>每天写这么多步</span>
          <NumberField
            label="固定步数" unit="步" min={1} max={STEP_LIMIT}
            value={s.fixed_step} onChange={(fixed_step) => patch({ fixed_step })} onBlur={onCommit}
          />
          <p className="hint">不管几点执行，每次都写入这个数（受单日上限约束）。</p>
        </div>
      )}

      {isSegments && (
        <div className="field">
          <span>各时段目标</span>
          <StepSegments
            segments={s.segments.length ? s.segments : ensureSegments([])}
            onChange={(segments) => patch({ segments })}
          />
          <p className="hint">按执行时刻所在时段取区间随机；段内最少=最多就是固定值。时区与执行时区一致。</p>
        </div>
      )}

      {isIncremental && (
        <>
          <div className="field">
            <span>每次在当天已有步数上再走</span>
            <div className="field-row step-inc-row">
              <NumberField
                label="每次最少追加步数" unit="步" min={0} max={MAX_INC_STEP}
                value={s.inc_min} onChange={(inc_min) => patch({ inc_min })} onBlur={onCommit}
              />
              <span aria-hidden="true">–</span>
              <NumberField
                label="每次最多追加步数" unit="步" min={0} max={MAX_INC_STEP}
                value={s.inc_max} onChange={(inc_max) => patch({ inc_max })} onBlur={onCommit}
              />
            </div>
          </div>
          <label className="field">
            <span>今日目标（可选，留 0 表示不设）</span>
            <NumberField
              label="今日目标步数" unit="步" min={0} max={STEP_LIMIT}
              value={s.daily_goal} onChange={(daily_goal) => patch({ daily_goal })} onBlur={onCommit}
            />
            <p className="hint">
              设了今日目标后，会把还差多少步按今天剩余次数均分，每次按实际步数重算，收工正好到目标；此时「每次追加」区间不生效。
            </p>
          </label>
          <p className="hint">每日递增必须知道当天已有步数，回读校验会强制开启。</p>
        </>
      )}

      {/* 通用约束：小白也能看懂的两个开关 / 数字 */}
      <div className="field-grid">
        <div className="field">
          <span>单日上限（留 0 表示不限制）</span>
          <NumberField
            label="单日上限" unit="步" min={0} max={STEP_LIMIT}
            value={s.daily_cap} onChange={(daily_cap) => patch({ daily_cap })} onBlur={onCommit}
          />
        </div>
        <div className="field">
          <span>只增不减</span>
          <div className="toggle-row">
            <label className="switch">
              <input
                type="checkbox" role="switch" aria-label="只增不减"
                checked={s.keep_higher}
                onChange={(e) => patch({ keep_higher: e.target.checked })}
              />
              <span className="track" />
            </label>
            <span className="muted">{s.keep_higher ? "已开启" : "已关闭"}</span>
          </div>
          <p className="hint">当天已有更高步数时，不写更低的值，改为在已有步数上追加。</p>
        </div>
      </div>

      {errors.length > 0 && (
        <ul className="step-errors" role="alert">
          {errors.map((e) => <li key={e}>{e}</li>)}
        </ul>
      )}
      {warnings.length > 0 && (
        <ul className="step-warnings">
          {warnings.map((w) => <li key={w}>{w}</li>)}
        </ul>
      )}

      {taskId && <StepPreview settings={s} schedule={schedule} taskId={taskId} current={current} />}

      <div className="step-more">
        <Group title="执行节奏与间隔" open={open("rhythm")} onToggle={() => toggle("rhythm")}>
          {onChangeSchedule && <div className="field">
            <span>随机延迟</span>
            <RandomDelay
              value={schedule.jitter_mins}
              onChange={(jitter_mins) => onChangeSchedule({ jitter_mins })}
              onBlur={onCommit}
            />
          </div>}
          <div className="field">
            <span>两次执行最小间隔（0 = 不限）</span>
            <NumberField
              label="最小间隔" unit="分钟" min={0} max={720}
              value={s.min_gap_mins} onChange={(min_gap_mins) => patch({ min_gap_mins })} onBlur={onCommit}
            />
            <p className="hint">
              距上次成功写入不足这个时间：定时触发直接跳过（不算失败），手动执行会先弹确认让你决定要不要照常执行。
            </p>
          </div>
          {!isIncremental && (
            <div className="field">
              <span>已高于目标时追加</span>
              <div className="field-row step-inc-row">
                <NumberField
                  label="高于目标时最少追加步数" unit="步" min={0} max={MAX_INC_STEP}
                  value={s.inc_min} onChange={(inc_min) => patch({ inc_min })} onBlur={onCommit}
                />
                <span aria-hidden="true">–</span>
                <NumberField
                  label="高于目标时最多追加步数" unit="步" min={0} max={MAX_INC_STEP}
                  value={s.inc_max} onChange={(inc_max) => patch({ inc_max })} onBlur={onCommit}
                />
              </div>
              <p className="hint">只在「只增不减」开启且开启回读校验时生效。</p>
            </div>
          )}
        </Group>

        <Group title="校验与容错" open={open("check")} onToggle={() => toggle("check")}>
          <div className="field">
            <span>写入后回读校验</span>
            <div className="toggle-row">
              <label className="switch">
                <input
                  type="checkbox" role="switch" aria-label="写入后回读校验"
                  checked={s.verify}
                  disabled={isIncremental}
                  onChange={(e) => patch({ verify: e.target.checked })}
                />
                <span className="track" />
              </label>
              <span className="muted">{s.verify ? "已开启" : "已关闭"}</span>
            </div>
            {isIncremental && <p className="hint">每日递增需要读取当天已有步数，此项固定开启。</p>}
          </div>
          <div className="field-grid">
            <div className="field">
              <span>回读重试次数</span>
              <NumberField
                label="回读重试次数" unit="次" min={1} max={5}
                value={s.readback_retries} onChange={(readback_retries) => patch({ readback_retries })} onBlur={onCommit}
              />
            </div>
            <div className="field">
              <span>重试间隔</span>
              <NumberField
                label="回读重试间隔" unit="秒" min={1} max={10}
                value={s.readback_interval_secs} onChange={(readback_interval_secs) => patch({ readback_interval_secs })} onBlur={onCommit}
              />
            </div>
          </div>
          <div className="field">
            <span>回读对不上时补写一次</span>
            <div className="toggle-row">
              <label className="switch">
                <input
                  type="checkbox" role="switch" aria-label="回读对不上时补写一次"
                  checked={s.repost_on_mismatch}
                  onChange={(e) => patch({ repost_on_mismatch: e.target.checked })}
                />
                <span className="track" />
              </label>
              <span className="muted">{s.repost_on_mismatch ? "已开启" : "已关闭"}</span>
            </div>
            <p className="hint">回读值与目标不一致时，在当前值上追加一次（最多一次）再回读；仍不一致才记失败。</p>
          </div>
        </Group>

        <Group title="高级：区间折算与每日浮动" open={open("advanced")} onToggle={() => toggle("advanced")}>
          {isRange && (
            <>
              <div className="field">
                <span>按时刻折算</span>
                <div className="toggle-row">
                  <label className="switch">
                    <input
                      type="checkbox" role="switch" aria-label="按时刻折算"
                      checked={!noRamp}
                      onChange={(e) => patch({ ramp_floor_pct: e.target.checked ? 60 : 100 })}
                    />
                    <span className="track" />
                  </label>
                  <span className="muted">{noRamp ? "已关闭：任意时刻都在完整区间随机" : "已开启：越早折算比例越低"}</span>
                </div>
              </div>
              {!noRamp && (
                <div className="field-grid">
                  <div className="field">
                    <span>起步比例（%）</span>
                    <NumberField
                      label="折算起步比例" unit="%" min={30} max={100}
                      value={s.ramp_floor_pct} onChange={(ramp_floor_pct) => patch({ ramp_floor_pct })} onBlur={onCommit}
                    />
                  </div>
                  <div className="field">
                    <span>满额时刻</span>
                    <input
                      type="time"
                      aria-label="折算满额时刻"
                      value={s.ramp_end}
                      onChange={(e) => {
                        if (e.target.value) patch({ ramp_end: e.target.value });
                      }}
                    />
                  </div>
                </div>
              )}
              <p className="hint">折算只作用于「区间随机」：执行时刻越早，写入目标越接近 {s.ramp_floor_pct}%，到满额时刻后用完整区间。</p>
            </>
          )}
          {!isRange && <p className="hint">区间折算只作用于「区间随机」模式，当前模式不受影响。</p>}
          {isRange && (
            <div className="field">
              <span>每日浮动（0–15%，留 0 表示不浮动）</span>
              <NumberField
                label="每日浮动百分比" unit="%" min={0} max={15}
                value={s.daily_swing_pct}
                onChange={(daily_swing_pct) => patch({ daily_swing_pct })}
                onBlur={onCommit}
              />
              <p className="hint">
                每天按「任务 + 日期」算一个稳定系数（±N%），当天每次执行共用，让每天不是同一串数字。设了今日目标时不生效。
              </p>
            </div>
          )}
        </Group>

        <Group title="设备与自动绑定" open={open("device")} onToggle={() => toggle("device")}>
          <DevicePicker taskId={taskId} value={s.device_id} onChange={(device_id) => patch({ device_id })} />
          <div className="field">
            <span>自动绑定测试设备</span>
            <div className="toggle-row">
              <label className="switch">
                <input
                  type="checkbox" role="switch" aria-label="自动绑定测试设备"
                  checked={s.auto_bind}
                  onChange={(e) => patch({ auto_bind: e.target.checked })}
                />
                <span className="track" />
              </label>
              <span className="muted">{s.auto_bind ? "已开启" : "已关闭"}</span>
            </div>
            <p className="hint">
              从未绑定过设备的账号，第一次刷步会自动绑定一个虚拟测试设备（小米手环 2），否则微信运动不会同步；关闭后这类账号只会报「未绑定任何设备」。
            </p>
          </div>
          <p className="hint">微信运动要生效还需在 Zepp Life App 完成两步：用 Zepp Life 账号登录（不是小米账号），再到「我的 → 第三方接入」绑定微信。</p>
        </Group>
      </div>
    </div>
  );
}

/** 指定设备下拉：只在展开时拉一次账号已绑定的设备，不自动绑新设备。 */
function DevicePicker({ taskId, value, onChange }: { taskId?: string; value: string; onChange: (id: string) => void }) {
  const [list, setList] = useState<ZeppDeviceView[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);

  useEffect(() => {
    if (!taskId || value || list !== null || loading) return;
    let alive = true;
    setLoading(true);
    api.zeppListDevices(taskId)
      .then((v) => { if (alive) { setList(v); setError(null); } })
      .catch((e) => { if (alive) setError(String(e)); })
      .finally(() => { if (alive) setLoading(false); });
    return () => { alive = false; };
  }, [taskId, value]);

  return (
    <div className="field">
      <span>指定设备</span>
      <div className="field-row">
        <select
          aria-label="指定设备"
          value={value}
          onChange={(e) => onChange(e.target.value)}
          disabled={!taskId || loading}
        >
          <option value="">自动（默认设备）</option>
          {(list ?? []).map((d) => (
            <option key={d.device_id} value={d.device_id}>
              {d.display_name || d.device_id}{d.is_default ? "（默认）" : ""}
            </option>
          ))}
          {/* 已保存的指定设备不在当前列表里：保留选项，让用户看得见，而不是悄悄丢 */}
          {value && !(list ?? []).some((d) => d.device_id === value) && (
            <option value={value}>{value}（已不在绑定列表）</option>
          )}
        </select>
        {loading && <span className="muted">正在读取设备列表…</span>}
        {error && <span className="hint" role="alert">读取设备失败：{error}</span>}
      </div>
      <p className="hint">留「自动」按现有规则选设备；指定后只提交到这一台，找不到会失败，不会回退到其他设备。</p>
    </div>
  );
}
