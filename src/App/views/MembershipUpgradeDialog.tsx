import { X } from "lucide-react";
import BaseDialog from "../../BaseDialog";
import type { CloudCtl } from "../useCloud";
import MembershipPart from "./MembershipPart";
import type { MembershipTab } from "./membershipModel";

interface Props {
  cloud: CloudCtl;
  /** 打开时落在哪个分区：顶栏徽章开会员卡概览，升级入口默认落在套餐比较 */
  initialTab?: MembershipTab;
  /** 打开时直接弹出哪个内部弹窗（概览里的「兑换会员码」「通知记录」入口） */
  initialDialog?: "redeem" | "notices";
  /** 打开后自动按当前档月付价下单（到期提醒条的一键续费） */
  autoRenew?: boolean;
  /** 从任务卡超额引导来：付款到账后由调用方关弹框并回到那张卡 */
  returnTask?: { id: string; name: string } | null;
  onReturnTask?: () => void;
  onClose: () => void;
  onNotify: (text: string) => void;
}

/**
 * 会员中心弹框：唯一的会员操作界面——会员卡、套餐比较、订单记录、推荐有礼、
 * 兑换码与支付都在这里完成；云端中心概览只留只读会员摘要卡。
 */
export default function MembershipUpgradeDialog({
  cloud,
  initialTab = "plans",
  initialDialog,
  autoRenew = false,
  returnTask,
  onReturnTask,
  onClose,
  onNotify,
}: Props) {
  const accountEmail = cloud.dashboard?.email ?? cloud.cloud?.account_email ?? "";
  return (
    <BaseDialog
      className="location-dialog membership-upgrade-dialog"
      aria-label="会员中心"
      onDismiss={onClose}
    >
      <div className="membership-upgrade-head">
        <div>
          <h2>会员中心</h2>
          <p>
            {returnTask
              ? `升级会员后，回到「${returnTask.name}」继续设置云端执行。`
              : "预付到期不自动扣款，权益由服务端判定。"}
          </p>
        </div>
        <button className="icon-btn" type="button" aria-label="关闭会员中心" onClick={onClose}>
          <X size={18} aria-hidden="true" />
        </button>
      </div>
      <div className="membership-upgrade-body">
        <MembershipPart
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
        />
      </div>
    </BaseDialog>
  );
}
