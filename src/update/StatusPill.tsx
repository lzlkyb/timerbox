import { progressPercent } from "../api";
import type { UpdateController } from "../useUpdate";

interface Props {
  update: UpdateController;
}

type Tone = "ok" | "warn" | "danger" | "progress" | "muted";

/**
 * 「关于」卡片里的更新状态胶囊。
 *
 * 为什么要有：用户想问「我是不是最新版」时，答案不该只藏在右下角那个徽章上 ——
 * 窗口一窄、切到别的视图，那个入口就不起眼了。关于卡片才是「我这版是什么」
 * 的天然落点。
 *
 * 七态压成一个药丸，只留两个动作：有下文时点胶囊回到弹框，另有「检查更新」。
 * 颜色只用现有语义色，不按状态各配一种：这套界面只有一个 accent。
 */
export default function StatusPill({ update }: Props) {
  const { state, policy, lastCheckedAt, openPanel, check, busy } = update;
  const percent = progressPercent(state);
  const version = state.info?.version;

  let label: string;
  let tone: Tone;
  let detail: string | undefined;
  let openable = false;

  if (policy) {
    // 强制更新优先：别的状态在遮罩下都看不到
    label = "需要更新";
    tone = "danger";
    openable = true;
  } else if (state.phase === "ready" || state.phase === "verifying") {
    label = state.phase === "ready" ? "已安装，待重启" : "正在校验";
    tone = "progress";
    openable = true;
  } else if (state.phase === "installing") {
    label = "正在安装";
    tone = "progress";
  } else if (state.phase === "downloading") {
    label = percent === null ? "下载中" : `下载中 ${percent}%`;
    tone = "progress";
    openable = true;
  } else if (state.phase === "staged") {
    label = version ? `已就绪 v${version}` : "已就绪";
    tone = "ok";
    openable = true;
  } else if (state.phase === "available") {
    label = version ? `有新版本 v${version}` : "有新版本";
    tone = "warn";
    openable = true;
  } else if (state.phase === "checking") {
    label = "检查中…";
    tone = "muted";
  } else if (state.phase === "error") {
    const upToDate = state.errorKind === "up-to-date";
    label = upToDate ? "已是最新" : state.errorKind === "install" ? "安装未完成"
      : state.errorKind === "signature" ? "校验失败" : state.errorSource === "download" ? "下载未完成" : "更新失败";
    tone = upToDate ? "ok" : "danger";
    // 原始错误串放进 title：用户反馈时这是唯一能复制到的技术细节
    detail = state.error ?? undefined;
    openable = true;
  } else {
    // idle：查过才算「已是最新」。没查过就替用户下结论，是在编。
    // 两者颜色必须分开：灰的是「不知道」，绿的是「确认没问题」。
    const checked = Boolean(lastCheckedAt);
    label = checked ? "已是最新" : "尚未检查";
    tone = checked ? "ok" : "muted";
  }

  const className = `status-pill tone-${tone}`;

  return (
    <span className="about-update">
      {openable ? (
        <button type="button" className={className} onClick={openPanel} title={detail ?? "查看更新详情"}>
          {label}
        </button>
      ) : (
        <span className={className} title={detail}>
          {label}
        </span>
      )}
      <button type="button" className="link-btn" onClick={check} disabled={busy}>
        检查更新
      </button>
    </span>
  );
}
