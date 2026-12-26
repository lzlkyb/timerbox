import { ChevronRight } from "lucide-react";
import NumberField from "../NumberField";
import { formatRange, MAX_STEP_LIMIT, STEP_MODES, stepModeLabel, type StepMode, type StepSettings } from "../zeppPlan";
import { stepModePatch } from "../TaskCard/ZeppFields";

export function stepTarget(s: StepSettings) {
  switch (s.step_mode) {
    case "range":
      return formatRange(s.min_step, s.max_step);
    case "fixed":
      return formatRange(s.fixed_step, s.fixed_step);
    case "segments":
      return s.segments.length + " 个时段";
    case "incremental":
      return s.daily_goal ? "目标 " + formatRange(s.daily_goal, s.daily_goal) : "+" + formatRange(s.inc_min, s.inc_max);
  }
}

export default function StepTarget({
  currentStep,
  updateStep,
  custom,
}: {
  currentStep: StepSettings;
  updateStep: (patch: Partial<StepSettings>) => void;
  custom: () => void;
}) {
  const inverted = currentStep.step_mode === "range" && currentStep.min_step > currentStep.max_step;
  return (
    <div className={inverted ? "create-targets is-error" : "create-targets"}>
      <select
        aria-label="目标方式"
        value={currentStep.step_mode}
        onChange={(event) => {
          const mode = event.target.value as StepMode;
          updateStep(stepModePatch(currentStep, mode));
          if (mode === "segments" || mode === "incremental") custom();
        }}
      >
        {STEP_MODES.map((mode) => (
          <option key={mode} value={mode}>
            {stepModeLabel(mode)}
          </option>
        ))}
      </select>
      {currentStep.step_mode === "range" ? (
        <>
          <NumberField
            label="最少步数"
            unit="步"
            max={MAX_STEP_LIMIT}
            value={currentStep.min_step}
            onChange={(min_step) => updateStep({ min_step })}
          />
          至
          <NumberField
            label="最多步数"
            unit="步"
            max={MAX_STEP_LIMIT}
            value={currentStep.max_step}
            onChange={(max_step) => updateStep({ max_step })}
          />
        </>
      ) : currentStep.step_mode === "fixed" ? (
        <NumberField
          label="固定步数"
          unit="步"
          min={1}
          max={MAX_STEP_LIMIT}
          value={currentStep.fixed_step}
          onChange={(fixed_step) => updateStep({ fixed_step })}
        />
      ) : (
        <button type="button" className="create-link" onClick={() => custom()}>
          {stepTarget(currentStep)}
          <ChevronRight size={14} />
        </button>
      )}
    </div>
  );
}
