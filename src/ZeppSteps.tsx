import { Check } from "lucide-react";

/** 前两步的完成勾选：0=已注册 Zepp Life 账号，1=已在第三方接入绑定微信 */
export type ZeppChecks = [boolean, boolean];

const ACK_KEY = "timerbox.zeppStepsAck";

/**
 * 用户是否已经看过并确认过刷步三步引导。
 * 确认过之后，新建刷步任务默认把引导折叠起来，只留一行入口。
 * localStorage 在隐私模式下会抛：当作没确认过，只是下次还会自动展开。
 */
export function zeppStepsAcked(): boolean {
  try {
    return localStorage.getItem(ACK_KEY) === "1";
  } catch {
    return false;
  }
}

export function ackZeppSteps(): void {
  try {
    localStorage.setItem(ACK_KEY, "1");
  } catch {
    /* 记不住只影响下次是否自动展开 */
  }
}

/** 刷步前要在 Zepp Life App 里完成的三步：前两步用户做，第三步软件已自动完成 */
export function ZeppSteps({
  checks,
  onCheck,
  compact = false,
}: {
  checks?: ZeppChecks;
  onCheck?: (next: ZeppChecks) => void;
  compact?: boolean;
}) {
  const items: { title: string; desc: string; auto?: boolean }[] = [
    { title: "注册 Zepp Life 账号", desc: "用 Zepp Life App 注册的账号（不是小米账号）" },
    { title: "绑定微信运动", desc: "Zepp Life App：我的 → 第三方接入 → 微信" },
    {
      title: "绑定测试设备",
      desc: "首次刷步自动绑定一个虚拟测试设备（小米手环 2），不需要再去第三方网站",
      auto: true,
    },
  ];
  return (
    <div className="zepp-steps" role="group" aria-label="刷步前准备步骤">
      <p className="zepp-steps-title">
        {compact ? "刷步前确认完成前 2 步" : "刷步前在 Zepp Life App 完成前 2 步，之后自动同步"}
      </p>
      {items.map((item, index) => {
        const checkable = index < 2 && !!onCheck && !!checks;
        const checked = checkable && checks[index] === true;
        return (
          <div key={item.title} className={"zepp-step" + (item.auto ? " auto" : "") + (checked ? " done" : "")}>
            {checkable ? (
              <input
                type="checkbox"
                className="zepp-check"
                aria-label={item.title}
                checked={checked}
                onChange={() => {
                  const next: ZeppChecks = [checks[0], checks[1]];
                  next[index] = !next[index];
                  onCheck!(next);
                }}
              />
            ) : (
              <span className="zepp-mark" aria-hidden="true">
                {item.auto ? <Check size={12} /> : index + 1}
              </span>
            )}
            <div className="zepp-step-body">
              <span className="zepp-step-title">
                {item.title}
                {item.auto && <span className="zepp-badge">软件自动</span>}
              </span>
              <p className="zepp-step-desc">{item.desc}</p>
            </div>
          </div>
        );
      })}
    </div>
  );
}
