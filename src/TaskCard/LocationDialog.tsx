import { Monitor } from "lucide-react";
import type { TaskConfig } from "../api";
import type { CloudCtl } from "../App/useCloud";
import BaseDialog from "../BaseDialog";
import { trialBlocked, trialLabel } from "../App/views/TrialPanel";
import CloudAccess from "../App/views/CloudAccess";

export type LocationAction = "enable" | "local" | "run";

interface Props {
  action: LocationAction;
  task: TaskConfig;
  cloud?: CloudCtl;
  onCancel: () => void;
  onUpgrade?: () => void;
  onContinue: () => void | Promise<void>;
  /** 注册成功且获得注册赠礼时的全局提示 */
  onNotice?: (text: string) => void;
}

export default function LocationDialog({ action, task, cloud, onCancel, onContinue, onNotice, onUpgrade }: Props) {
  const trial = cloud?.dashboard?.membership?.trial;
  const local = action === "local";
  const claiming = task.kind === "daily-checkin" && task.site === "agentrouter-claim";
  const loginInfo = claiming ? "AgentRouter 用户 ID、站内密码和个人令牌" : task.kind === "daily-checkin" ? (task.site === "agentrouter" ? "仅用于查询余额与流水的用户 ID 和访问令牌" : "该账号的签到访问令牌") : task.kind === "site-checkin" ? "站点登录会话" : "Zepp 账号和密码";
  return (
    <BaseDialog
      aria-label={local ? "切回本地执行" : "连接云端"}
      onDismiss={onCancel}
      blocked={Boolean(cloud?.busy)}
    >
      {local ? (
        <div className="panel cloud-login-card">
          <div className="cloud-login-mark"><Monitor size={21} aria-hidden="true" /></div>
          <h2>切回本地执行？</h2>
          <p>「{task.name}」将由这台电脑按原计划执行，关机时无法运行。
            {cloud?.cloud?.paired === false
              ? "设备已断开，请在云端核对任务是否停止并清理登录信息。"
              : "如果没有其他任务共用，云端保存的登录信息将被删除。"}
          </p>
          <div className="cloud-access-actions">
            <button className="btn btn-ghost" type="button" onClick={onCancel}>取消</button>
            <button className="btn btn-primary" type="button" onClick={onContinue}>确认切回本地</button>
          </div>
        </div>
      ) : action === "enable" && cloud?.cloud?.paired ? (
        <div className="panel cloud-login-card">
          <h2>切换到云端执行？</h2>
          {trial && trial.state !== "paid" && <p>{trialLabel(trial)}{trial.state === "eligible" && "，到期暂停，不自动扣款。"}</p>}
          <p>将加密上传{loginInfo}，{claiming ? "关机也能自动领取，切回本地后删除云端凭据。" : <>由云端按计划执行「{task.name}」。交接后本机不再运行，关机也能执行。</>}</p>
          <div className="cloud-access-actions">
            <button className="btn btn-ghost" onClick={onCancel}>取消</button>
            {trialBlocked(trial) && onUpgrade ? <button className="btn btn-primary" onClick={onUpgrade}>查看套餐</button>
              : <button className="btn btn-primary" disabled={trialBlocked(trial)} onClick={onContinue}>确认切换到云端</button>}
          </div>
        </div>
      ) : cloud && (
        <CloudAccess
          cloud={cloud}
          purpose={action === "run"
            ? `连接成功后，立即在云端执行「${task.name}」。`
            : `连接后请确认是否加密上传${loginInfo}，由云端按原计划执行「${task.name}」。`}
          onConnected={action === "enable" ? () => undefined : onContinue}
          onCancel={onCancel}
          onNotice={onNotice}
        />
      )}
    </BaseDialog>
  );
}
