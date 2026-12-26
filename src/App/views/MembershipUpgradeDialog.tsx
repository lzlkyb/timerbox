import { usePageScene } from "../../agent/pageCompanion";
import { X } from "lucide-react";
import BaseDialog, { useDialogExit } from "../../BaseDialog";
import type { CloudCtl } from "../useCloud";
import MembershipPart from "./MembershipPart";
import type { MembershipTab, RenewalQuote } from "./membershipModel";

interface Props {
  inline: boolean;
  active: boolean;
  cloud: CloudCtl;
  /** 打开时落在哪个分区：顶栏徽章开会员卡概览，升级入口默认落在套餐比较 */
  initialTab?: MembershipTab;
  /** 打开时直接弹出哪个内部弹窗（概览里的「兑换会员码」「通知记录」入口） */
  initialDialog?: "redeem" | "notices";
  /** 打开后自动按当前档月付价下单（到期提醒条的一键续费） */
  autoRenew?: RenewalQuote;
  /** 从任务卡超额引导来：付款到账后由调用方关弹框并回到那张卡 */
  returnTask?: { id: string; name: string } | null;
  onReturnTask?: () => void;
  onClose: () => void;
  onNotify: (text: string) => void;
  onOpenLogs: () => void;
}

export default function MembershipUpgradeDialog({
  inline,
  active,
  cloud,
  initialTab = "plans",
  initialDialog,
  autoRenew,
  returnTask,
  onReturnTask,
  onClose,
  onNotify,
  onOpenLogs,
}: Props) {
  usePageScene(active && inline, "membership", "membership");
  const { content: header, dismiss } = useDialogExit(onClose);
  const accountEmail = cloud.dashboard?.email ?? cloud.cloud?.account_email ?? "";
  const content = (
    <MembershipPart
      inline={inline}
      initialTab={initialTab}
      initialDialog={initialDialog}
      autoRenew={autoRenew}
      accountEmail={accountEmail}
      onChanged={async () => {
        await cloud.refreshDashboard();
      }}
      returnTaskName={returnTask?.name ?? null}
      onReturnTask={onReturnTask}
      notify={onNotify}
      onOpenLogs={inline ? onOpenLogs : undefined}
    />
  );
  if (inline) {
    return <section id="view-membership" className="secondary" aria-label="会员中心" hidden={!active}>{content}</section>;
  }
  return (
    <BaseDialog
      className="location-dialog membership-upgrade-dialog"
      aria-label="会员中心"
      onDismiss={dismiss}
    >
      <div className="membership-upgrade-head" ref={header}>
        <div>
          <h2>会员中心</h2>
          <p>
            {returnTask
              ? `升级会员后，回到「${returnTask.name}」继续设置云端执行。`
              : "预付到期不自动扣款，权益由服务端判定。"}
          </p>
        </div>
        <button className="icon-btn" type="button" aria-label="关闭会员中心" onClick={dismiss}>
          <X size={18} aria-hidden="true" />
        </button>
      </div>
      <div className="membership-upgrade-body">
        {content}
      </div>
    </BaseDialog>
  );
}
