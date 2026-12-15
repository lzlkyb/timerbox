import { useEffect, useState } from "react";
import { Sparkles, X } from "lucide-react";
import { compareVersion } from "../changelog";
import { PENDING_VERSION_KEY } from "../useUpdate";

/**
 * 上次运行过的版本。
 *
 * 刻意**不复用**更新历史那个 `lastSeenVersion`：那个记的是「用户上次翻阅历史
 * 时的版本」，写回它会顺手清掉导航上的未读点 —— 用户刚升级、还没看说明，
 * 红点就没了。
 */
const LAST_RUN_KEY = "timerbox_last_run_version";

/** 一次性提示，自动隐去；用户也可以手动关掉。 */
const AUTO_HIDE_MS = 9000;

interface Props {
  /** 当前运行的版本（package.json 里那份） */
  currentVersion: string;
  /** 「查看更新内容」：跳到设置页并展开更新历史 */
  onOpenHistory: () => void;
  onRetry?: () => void;
}

/**
 * 升级后首次启动的欢迎条。
 *
 * 补的是一段「结束」：装完重启回来，界面和升级前一模一样，用户不知道
 * 这次升了什么 —— 更新历史页做了也没有入口指向它。
 *
 * 只在**版本号变化**的那次启动出现：首次安装没有上次记录，不显示，
 * 免得新用户以为自己刚升级过。
 */
export default function UpgradeWelcomeBar({ currentVersion, onOpenHistory, onRetry }: Props) {
  const [fromVersion, setFromVersion] = useState<string | null>(null);
  const [incomplete, setIncomplete] = useState<string | null>(null);
  const [hidden, setHidden] = useState(false);

  useEffect(() => {
    if (!currentVersion) return;
    let last: string | null = null;
    try {
      last = localStorage.getItem(LAST_RUN_KEY);
      const target = localStorage.getItem(PENDING_VERSION_KEY);
      if (target) {
        localStorage.removeItem(PENDING_VERSION_KEY);
        if (compareVersion(currentVersion, target) < 0) setIncomplete(target);
      }
      localStorage.setItem(LAST_RUN_KEY, currentVersion);
    } catch {
      // 存储不可用（隐私模式等）：静默降级为不显示
      return;
    }
    if (last && compareVersion(currentVersion, last) > 0) setFromVersion(last);
  }, [currentVersion]);

  useEffect(() => {
    if (!fromVersion || incomplete) return;
    const timer = setTimeout(() => setHidden(true), AUTO_HIDE_MS);
    return () => clearTimeout(timer);
  }, [fromVersion, incomplete]);

  if ((!fromVersion && !incomplete) || hidden) return null;

  return (
    <div className="upgrade-welcome" role="status">
      <Sparkles size={13} aria-hidden="true" />
      <span className="uw-text">
        {incomplete ? <>上次更新未完成，当前 v{currentVersion}，目标 v{incomplete}</>
          : <>已升级到 <b>v{currentVersion}</b><em>从 v{fromVersion}</em></>}
      </span>
      <button type="button" className="uw-link" onClick={incomplete ? () => { setHidden(true); onRetry?.(); } : onOpenHistory}>
        {incomplete ? "重新检查" : "查看更新内容"}
      </button>
      <button
        type="button"
        className="uw-close"
        onClick={() => setHidden(true)}
        aria-label="关闭升级提示"
      >
        <X size={12} aria-hidden="true" />
      </button>
    </div>
  );
}
