import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { MODE_LABEL, THEME_MODES, type ThemeMode } from "../../theme";
import "./secondary.css";
import { GAP_LIMIT } from "../../normalize";
import NumberField from "../../NumberField";
import CloudInsecureNotice from "../CloudInsecureNotice";
import CloudVersion from "./CloudVersion";
import type { CloudCtl } from "../useCloud";
import type { UpdateController } from "../../useUpdate";
import ConfirmDialog from "../../ConfirmDialog";
import SettingsAbout from "./SettingsAbout";
import AiSettings from "./AiSettings";
import { isMacRuntime } from "../macWindow";
import type { SettingsCategory, SettingsLocation } from "../SettingsDirectory";

interface Props {
  category: SettingsCategory;
  location?: SettingsLocation | null;
  active: boolean;
  sky?: string;
  onSkyChange?: (value: string) => void;
  mode?: ThemeMode;
  onModeChange?: (mode: ThemeMode) => void;
  onOpenCloud?: () => void;
  notifications: boolean;
  onNotifications: (enabled: boolean) => Promise<boolean>;
  autostart: boolean;
  onAutostart: (enabled: boolean) => void;
  gapSeconds: number;
  onGapChange: (raw: string) => void;
  onGapBlur: () => void | Promise<boolean>;
  cloud: CloudCtl;
  /** 导航上点了「有更新」的红点：展开并滚到更新历史 */
  aboutFocus: number;
  /** 会话面板里的「模型设置」：递增一次，滚到 AI 管家分区 */
  aiFocus?: number;
  update: UpdateController;
}

/** 设置：开机自启、任务内账号间隔、云端控制面，以及关于与更新历史 */
export default function SettingsView({
  category, location,
  active, sky, onSkyChange, mode, onModeChange, onOpenCloud,
  notifications, onNotifications, autostart,
  onAutostart,
  gapSeconds,
  onGapChange,
  onGapBlur,
  cloud,
  aboutFocus,
  aiFocus = 0,
  update,
}: Props) {
  const state = cloud.cloud;
  const mac = isMacRuntime();
  const [reduced, setReduced] = useState(() => {
    try { return localStorage.getItem("timerbox.reducedMotion") === "true"; }
    catch { return false; }
  });
  const [notice, setNotice] = useState("");
  const [savedNotice, setSavedNotice] = useState("");
  const savedTimer = useRef<number | undefined>(undefined);
  const [savingNotifications, setSavingNotifications] = useState(false);
  const [sending, setSending] = useState(false);

  async function testNotification() {
    setSending(true);
    setNotice("");
    try {
      // 桌面插件的权限查询固定返回允许，只有实测能确认系统是否展示通知。
      await invoke("plugin:notification|notify", { options: { title: "TimerBox", body: "这是一条测试通知。" } });
      setNotice(mac ? "已请求发送。若未收到，请检查系统设置中的通知和专注模式。" : "已请求发送。若未收到，请检查 Windows 设置中的系统通知和勿扰模式。");
    } catch (error) {
      setNotice("发送失败，" + String(error));
    } finally {
      setSending(false);
    }
  }
  const [confirmUnpair, setConfirmUnpair] = useState(false);
  const canPair = !cloud.busy && cloud.code.trim() !== "";

  function announceSaved(message: string) {
    window.clearTimeout(savedTimer.current);
    setSavedNotice(message);
    savedTimer.current = window.setTimeout(() => setSavedNotice(""), 2400);
  }

  useEffect(() => () => window.clearTimeout(savedTimer.current), []);

  const root = useRef<HTMLElement>(null);
  useEffect(() => {
    const panel = root.current;
    if (!active || !location || !panel) return;
    let timer: number | undefined;
    let row: HTMLElement | null = null;
    // 玥玥的表单在读取模型配置后才挂载，定位请求要等到对应的行出现。
    const locate = () => {
      const target = location.target === "pair" && state?.paired ? "connection" : location.target;
      row = panel.querySelector<HTMLElement>('[data-setting="' + target + '"]');
      if (!row) return;
      observer.disconnect();
      const details = row.closest("details");
      if (details) details.open = true;
      const control = row.querySelector<HTMLElement>("input:enabled, select:enabled, button[aria-pressed=true]")
        ?? row.querySelector<HTMLElement>("button:enabled");
      row.tabIndex = -1;
      (control ?? row).focus({ preventScroll: true });
      row.scrollIntoView?.({ block: "center", behavior: reduced || window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" });
      row.dataset.located = "true";
      timer = window.setTimeout(() => row?.removeAttribute("data-located"), 2400);
    };
    const observer = new MutationObserver(locate);
    observer.observe(panel, { childList: true, subtree: true });
    locate();
    return () => {
      observer.disconnect();
      window.clearTimeout(timer);
      row?.removeAttribute("data-located");
    };
  }, [active, location, state?.paired]);

  async function doUnpair() {
    try {
      await cloud.unpair();
    } finally {
      setConfirmUnpair(false);
    }
  }

  return (
    <section ref={root} className="secondary settings-content" data-settings-category={category}
      data-reduced-motion={reduced} id="view-settings" hidden={!active} aria-label="设置">
      <p className="settings-save-status" role="status" aria-live="polite">{savedNotice}</p>
      <div className="panel settings-list" hidden={category !== "appearance"}>
        <div className="setting-row" data-setting="startup">
          <div>
            <label htmlFor="autostart">启动与托盘</label>
            <p id="autostart-hint">{mac ? "登录 Mac 后自动启动。关闭窗口后仍在后台运行，按 ⌘Q 退出。" : "登录 Windows 后自动启动。关闭窗口后仍在托盘运行，可从托盘菜单退出。"}</p>
          </div>
          <label className="secondary-line">
            开机自启动
            <span className="switch">
              <input id="autostart" type="checkbox" role="switch" aria-describedby="autostart-hint"
                checked={autostart} onChange={event => onAutostart(event.target.checked)} />
              <span className="track" />
            </span>
          </label>
        </div>
        {mode && onModeChange && <div className="setting-row" data-setting="theme">
          <div><strong>界面主题</strong><p>选择你偏好的明暗显示方式。</p></div>
          <div className="settings-theme-options" role="group" aria-label="外观主题">
            {THEME_MODES.map(value => <button key={value} aria-pressed={mode === value} onClick={() => { onModeChange(value); announceSaved("主题已更新"); }}>
              <span>{value === "system" ? "跟随系统" : MODE_LABEL[value]}
              </span>
            </button>)}
          </div>
        </div>}
        {onSkyChange && <div className="setting-row" data-setting="sky">
          <div><label htmlFor="sky">山谷光线</label><p>计划与执行回放共用同一片天空。</p></div>
          <select id="sky" value={sky} onChange={event => { onSkyChange(event.target.value); announceSaved("山谷光线已更新"); }}>
            <option value="auto">跟随本地时间</option><option value="morning">晨光</option>
            <option value="noon">暖阳</option><option value="sunset">晚霞</option><option value="night">星夜</option>
          </select>
        </div>}
        <div className="setting-row" data-setting="motion">
          <div><label htmlFor="motion">减少动画</label><p>关闭页面切换、面板进入和按钮按压动效。</p></div>
          <span className="switch">
            <input id="motion" type="checkbox" role="switch" checked={reduced} onChange={event => {
              const enabled = event.target.checked;
              setReduced(enabled);
              try { localStorage.setItem("timerbox.reducedMotion", String(enabled)); } catch { /* 本次会话仍然有效 */ }
              announceSaved(enabled ? "已减少界面动画" : "已恢复界面动画");
            }} />
            <span className="track" />
          </span>
        </div>
        <div className="setting-row" data-setting="notification">
          <div>
            <label htmlFor="task-notifications">任务通知</label>
            <p>本机任务失败、需要核实或重新授权时提醒。通知权限由 {mac ? "macOS" : "Windows"} 管理。</p>
            {notice && <p role="status">{notice}</p>}
          </div>
          <div className="secondary-line">
            <button className="btn btn-ghost btn-sm" disabled={sending} onClick={() => void testNotification()}>发送测试通知</button>
            <span className="switch">
              <input id="task-notifications" type="checkbox" role="switch" checked={notifications}
                disabled={savingNotifications} onChange={async event => {
                  setSavingNotifications(true);
                  const saved = await onNotifications(event.target.checked);
                  setSavingNotifications(false);
                  if (saved) announceSaved("通知偏好已保存");
                }} />
              <span className="track" />
            </span>
          </div>
        </div>
      </div>
      <div className="panel settings-list" hidden={category !== "execution"}>
        <div className="setting-row" data-setting="gap">
          <div>
            <label htmlFor="account-gap">任务内账号间隔</label>
            <p id="account-gap-hint">两次账号执行之间的等待时间，可降低请求过于频繁的概率。范围 0–{GAP_LIMIT} 秒。</p>
          </div>
          <div className="setting-unit">
            <NumberField
              id="account-gap"
              label="任务内账号间隔"
              unit="秒"
              unitId="account-gap-unit"
              min={0}
              max={GAP_LIMIT}
              value={gapSeconds}
              describedBy="account-gap-unit account-gap-hint"
              onChange={(value) => {
                if (value >= 0 && value <= GAP_LIMIT) onGapChange(String(value));
              }}
              onBlur={async () => {
                const saved = await onGapBlur();
                announceSaved(saved === false ? "账号间隔保存失败，请检查提示后重试" : "账号间隔已保存");
              }}
            />
          </div>
        </div>
      </div>

      <div hidden={category !== "pet"}>
        <AiSettings
          active={active && category === "pet"}
          focusSignal={aiFocus}
          aiDailyLimit={cloud.dashboard?.membership?.entitlements?.ai_daily_limit}
        />
      </div>

      <div hidden={category !== "cloud"} className="panel settings-list cloud-panel">
        <div className="setting-row" data-setting="connection">
          <div><strong id="cloud-heading">连接状态</strong>
            <p>{state?.paired ? "此设备已配对，可同步任务计划。" : state ? "设备未配对，可在云端中心登录并连接。" : "正在读取设备状态。"}</p>
          </div>
          {onOpenCloud && <button className="btn btn-ghost btn-sm" onClick={onOpenCloud}>打开云端中心</button>}
        </div>
        {state?.paired && <div className="setting-row" data-setting="server">
          <div><strong>云端服务器</strong><p>{state.origin || state.default_origin}</p></div>
          <span className="cloud-badge ok">已连接</span>
        </div>}
        {!state?.paired && <div className="setting-row" data-setting="sync">
          <div><strong>任务同步</strong><p>配对后可将本机任务计划同步到云端。</p></div><span className="cloud-badge">未连接</span>
        </div>}
        <details className="cloud-panel" open={state?.paired || undefined}>
        <summary className="setting-row"><strong>高级配置：云端连接与配对</strong></summary>
        <p className="cloud-note">只有在任务卡上开启「由云端执行」的任务，才会把登录信息加密上传。</p>

        {state?.insecure && <CloudInsecureNotice />}

        {!state && <div className="setting-row" data-setting="server"><span role="status">{cloud.msg ? "未能获取连接状态" : "正在读取连接状态…"}</span><button className="btn btn-ghost btn-sm" onClick={cloud.reload}>重新读取</button></div>}
        {state && !state.paired && (
          <>
            <div className="setting-row" data-setting="server">
              <div>
                <label htmlFor="cloud-origin">服务器</label>
                {state?.default_is_placeholder ? (
                  // 官方服务器没配：不能再写「默认是官方服务器」，那等于指一个不存在的域名
                  <p id="cloud-origin-hint">
                    这个版本没有内置官方服务器地址，请填你自己的云端地址（必须 https）。
                  </p>
                ) : (
                  <p id="cloud-origin-hint">
                    默认是官方服务器；自托管就填自己的域名（必须 https）。
                  </p>
                )}
              </div>
              <div className="cloud-input">
                <input
                  id="cloud-origin"
                  aria-label="云端服务器"
                  aria-describedby="cloud-origin-hint"
                  value={cloud.origin}
                  placeholder={
                    state?.default_is_placeholder ? "https://你的域名" : (state?.default_origin ?? "")
                  }
                  onChange={(e) => cloud.setOrigin(e.target.value)}
                  onBlur={() => cloud.saveOrigin(cloud.origin)}
                />
                {!state?.default_is_placeholder && (
                  <button
                    className="btn btn-ghost"
                    onClick={() => cloud.saveOrigin("")}
                    disabled={cloud.busy}
                  >
                    恢复默认
                  </button>
                )}
              </div>
            </div>
            <div className="setting-row" data-setting="pair">
              <div>
                <label htmlFor="cloud-code">配对码</label>
                <p id="cloud-code-hint">
                  需要手动配对时，在云端网页控制台的「设备」页生成一次性配对码；通常可直接在云端中心登录并连接设备。
                </p>
              </div>
              <div className="cloud-input">
                <input
                  id="cloud-code"
                  aria-label="配对码"
                  aria-describedby="cloud-code-hint"
                  value={cloud.code}
                  placeholder="ABCD2345"
                  maxLength={12}
                  onChange={(e) => cloud.setCode(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && canPair) {
                      e.preventDefault();
                      void cloud.pair();
                    }
                  }}
                />
                <button
                  className="btn"
                  onClick={cloud.pair}
                  disabled={!canPair}
                >
                  连接
                </button>
              </div>
            </div>
          </>
        )}

        {state?.paired && (
          <div className="setting-row" data-setting="sync">
            <div>
              <span className="cloud-line">账号 {state.email}</span>
              <p>
                设备「{state.device_name}」· 上次同步 {cloud.time(state.last_sync)}
              </p>
            </div>
            <div className="cloud-input">
              <button className="btn" title="同步本机任务计划到云端" onClick={cloud.sync} disabled={cloud.busy}>
                同步任务计划
              </button>
              <button className="btn btn-ghost" onClick={() => setConfirmUnpair(true)} disabled={cloud.busy}>
                断开
              </button>
            </div>
          </div>
        )}

        {active && category === "cloud" && state && <CloudVersion cloud={cloud} state={state} />}

        {state?.revoked_notice ? (
          <p className="cloud-notice" role="status">
            {state.revoked_notice}
          </p>
        ) : null}
        {state?.last_error ? (
          <p className="cloud-error">同步失败：{state.last_error}</p>
        ) : null}
        {state?.cred_error ? (
          <div className="cloud-error cloud-error-row" role="alert">
            <span>云端登录信息没有更新：{state.cred_error}</span>
            <button
              className="btn btn-ghost btn-sm"
              onClick={() => void cloud.retryCreds()}
              disabled={cloud.busy}
            >
              重新上传
            </button>
          </div>
        ) : null}
        {cloud.msg ? (
          <p
            className={`cloud-msg cloud-msg-${cloud.msg.kind}`}
            role={cloud.msg.kind === "error" ? "alert" : "status"}
          >
            {cloud.msg.text}
          </p>
        ) : null}
        <p className="cloud-note">同步会更新云端任务计划；云端中心的「刷新」只重新读取状态和记录。开启「由云端执行」的任务可在电脑关机时按计划运行，结果会回到「执行日志」。</p>
        </details>
      </div>
      <div hidden={category !== "about"}>
        <SettingsAbout focusSignal={aboutFocus} update={update} />
      </div>

      {confirmUnpair && (
        <ConfirmDialog
          title="断开云端连接？"
          confirmLabel="确认断开"
          busy={cloud.busy}
          onCancel={() => setConfirmUnpair(false)}
          onConfirm={() => void doUnpair()}
        >
          <ul className="confirm-list">
            <li>由云端执行的任务会改回在这台电脑上执行。</li>
            <li>云端服务器上已上传的登录信息和凭据会被删除。</li>
            <li>本机保存的云端账号与设备令牌会被清除。</li>
          </ul>
        </ConfirmDialog>
      )}
    </section>
  );
}
