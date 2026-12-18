import { Plus, Trash2 } from "lucide-react";
import NumberField from "../NumberField";
import { STEP_LIMIT } from "../normalize";
import { MAX_SEGMENTS, parseHhmm24, type StepSegment } from "../zeppPlan";
import { addSegment, removeSegment, setSegmentEnd, setSegmentSteps } from "../zeppPresets";

interface Props {
  segments: StepSegment[];
  onChange: (segments: StepSegment[]) => void;
}

/**
 * 分时段目标编辑器：全天 00:00–24:00 首尾相接，每段一个步数区间。
 * 改某段的结束时刻，下一段的开始时刻跟着走；起始时刻由上一段决定，不单独可改。
 */
export default function StepSegments({ segments, onChange }: Props) {
  return (
    <div className="step-segments">
      <div className="step-seg-head" aria-hidden="true">
        <span>时段</span>
        <span>最少步数</span>
        <span>最多步数</span>
        <span />
      </div>
      {segments.map((seg, i) => {
        const last = i === segments.length - 1;
        return (
          <div className="step-seg-row" key={i}>
            <span className="step-seg-time">
              <span>{seg.from}</span>
              <span aria-hidden="true">–</span>
              {last ? (
                <span>24:00</span>
              ) : (
                <input
                  className={parseHhmm24(seg.to) === null ? "is-error" : ""}
                  aria-label={`第 ${i + 1} 段结束时间`}
                  value={seg.to}
                  placeholder="HH:MM"
                  maxLength={5}
                  onChange={(e) => {
                    const next = setSegmentEnd(segments, i, e.target.value);
                    // 输入中间态（如 "1"、"18:"）不合法：保留用户输入，失焦/校验时再提示
                    if (next) onChange(next);
                    else onChange(segments.map((s, idx) => (idx === i ? { ...s, to: e.target.value } : s)));
                  }}
                />
              )}
            </span>
            <NumberField
              label={`第 ${i + 1} 段最少步数`}
              unit="步"
              min={0}
              max={STEP_LIMIT}
              value={seg.min_step}
              onChange={(min_step) => onChange(setSegmentSteps(segments, i, { min_step }))}
            />
            <NumberField
              label={`第 ${i + 1} 段最多步数`}
              unit="步"
              min={0}
              max={STEP_LIMIT}
              value={seg.max_step}
              onChange={(max_step) => onChange(setSegmentSteps(segments, i, { max_step }))}
            />
            <button
              type="button"
              className="icon-btn"
              aria-label={`删除第 ${i + 1} 段`}
              title={segments.length <= 1 ? "至少保留一段" : "删除这一段（并入上一段）"}
              disabled={segments.length <= 1}
              onClick={() => onChange(removeSegment(segments, i))}
            >
              <Trash2 size={14} aria-hidden="true" />
            </button>
          </div>
        );
      })}
      <div className="field-row">
        <button
          type="button"
          className="btn btn-ghost btn-sm"
          disabled={segments.length >= MAX_SEGMENTS}
          onClick={() => onChange(addSegment(segments))}
        >
          <Plus size={14} aria-hidden="true" />加一段
        </button>
        <span className="muted">最多 {MAX_SEGMENTS} 段，须从 00:00 连续覆盖到 24:00</span>
      </div>
    </div>
  );
}
