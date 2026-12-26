import { usePageScene } from "../../agent/pageCompanion";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { observeMotion } from "../../motion";
import { invoke } from "@tauri-apps/api/core";
import { MODE_LABEL, THEME_MODES, type ThemeMode } from "../../theme";
import "./secondary.css";
import "./settings.css";
import { Bell, ChevronRight, CircleCheck, Laptop, Palette, Power, RefreshCw, Server, Sunset, Timer, Unplug, Wind } from "lucide-react";
import SettingRow from "./SettingRow";
import CompanionSettings from "../../agent/CompanionSettings";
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
import { SETTINGS_CATEGORIES, type SettingsCategory, type SettingsLocation } from "../SettingsDirectory";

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
  useLayoutEffect(() => observeMotion(reduced), [reduced]);
  const [notice, setNotice] = useState("");
  const [noticeText, setNoticeText] = useState("");
  usePageScene(active, "settings", cloud.syncing ? "syncing" : noticeText ? "changed" : "settings", category);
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

  function announce(message: string) {
    window.clearTimeout(savedTimer.current);
    setNoticeText(message);
    savedTimer.current = window.setTimeout(() => setNoticeText(""), 2400);
  }

  useEffect(() => {
    setNoticeText("");
    return () => window.clearTimeout(savedTimer.current);
  }, [category, active]);

  const root = useRef<HTMLElement>(null);
  useEffect(() => {
    const panel = root.current;
    if (!active || !location || !panel) return;
    let timer: number | undefined;
    let row: HTMLElement | null = null;
    // 模型表单在配置读取后才挂载，定位请求要等到对应的行出现。
    const locate = () => {
      // 隐藏的子选项定位到前置开关，搜索本身不能修改用户偏好。
      let target = location.target;
      if ((target === "pair" && state?.paired) || ((target === "pair" || target === "server") && !state && cloud.msg)) {
        target = "connection";
      }
      if (target === "quiet" && !panel.querySelector<HTMLInputElement>("#pet-proactiveReminders")?.checked) {
        target = "reminders";
        announce("开启主动提醒后，可设置免打扰时段");
      }
      if (target === "walk" || target === "area" || target === "sleep") {
        if (panel.querySelector('[data-setting="' + target + '"]')?.hasAttribute("hidden")) {
          if (panel.querySelector('.companion-modes[data-mode=quiet]')) {
            target = "companion";
            announce("切换为自然或活泼陪伴后可设置");
          } else if (panel.querySelector<HTMLInputElement>("#pet-fixedPosition")?.checked) {
            target = "fixed";
            announce("取消固定位置后可设置走动");
          } else {
            target = "walk";
            announce("开启自主走动后可设置活动范围");
          }
        }
      }
      row = panel.querySelector<HTMLElement>('[data-setting="' + target + '"]');
      if (!row) return;
      observer.disconnect();
      const details = row.closest("details");
      if (details) details.open = true;
      const control = row.querySelector<HTMLElement>('input[role="switch"]:enabled, button[aria-pressed=true]')
        ?? row.querySelector<HTMLElement>("input:enabled, select:enabled")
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
      <p className="settings-save-status" role="status" aria-live="polite">{noticeText}</p>
      <h1>{SETTINGS_CATEGORIES.find(item => item.id === category)?.label}</h1>
      <div hidden={category !== "general"}>
        <h2>启动与任务</h2>
        <div className="panel settings-list">
          <SettingRow name="startup" icon={Power} htmlFor="autostart" title="开机自启动"
            hint={mac ? "关闭窗口后仍在运行，按 ⌘Q 退出。" : "关闭窗口后仍在运行，可从托盘退出。"}>
            <span className="switch">
              <input id="autostart" type="checkbox" role="switch" aria-describedby="autostart-hint"
                checked={autostart} onChange={event => onAutostart(event.target.checked)} />
              <span className="track" />
            </span>
          </SettingRow>
          <SettingRow name="notification" icon={Bell} htmlFor="task-notifications" title="本机任务异常通知"
            hint={<>失败、待核实或需重新授权时提醒。{notice && <span role="status">{notice}</span>}</>}>
            <button className="btn btn-ghost btn-sm" disabled={sending} onClick={() => void testNotification()}>测试通知</button>
            <span className="switch">
              <input id="task-notifications" type="checkbox" role="switch" checked={notifications}
                disabled={savingNotifications} onChange={async event => {
                  setSavingNotifications(true);
                  const saved = await onNotifications(event.target.checked);
                  setSavingNotifications(false);
                  if (saved) announce("通知偏好已保存");
                }} />
              <span className="track" />
            </span>
          </SettingRow>
          <SettingRow name="gap" icon={Timer} htmlFor="account-gap" title="账号执行间隔" hint="同一任务内，两个账号之间的等待时间。">
            <div className="setting-unit">
              <NumberField
                id="account-gap"
                label="账号执行间隔"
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
                  announce(saved === false ? "账号间隔保存失败，请检查提示后重试" : "账号间隔已保存");
                }}
              />
            </div>
          </SettingRow>
        </div>
        <h2>外观</h2>
        <div className="panel settings-list">
          {mode && onModeChange && <SettingRow name="theme" icon={Palette} title="界面主题">
            <div className="settings-theme-options" role="group" aria-label="外观主题">
              {THEME_MODES.map(value => <button key={value} data-mode={value} aria-pressed={mode === value}
                onClick={() => { onModeChange(value); announce("主题已更新"); }}>
                <span className="settings-mini" aria-hidden="true"><i /><i /><i /></span>
                <span>{value === "system" ? "跟随系统" : MODE_LABEL[value]}<CircleCheck size={16} /></span>
              </button>)}
            </div>
          </SettingRow>}
          {onSkyChange && <SettingRow name="sky" icon={Sunset} htmlFor="sky" title="山谷光线" hint="用于计划和执行回放。">
            <select id="sky" value={sky} onChange={event => { onSkyChange(event.target.value); announce("山谷光线已更新"); }}>
              <option value="auto">跟随本地时间</option><option value="morning">晨光</option>
              <option value="noon">暖阳</option><option value="sunset">晚霞</option><option value="night">星夜</option>
            </select>
          </SettingRow>}
          <SettingRow name="motion" icon={Wind} htmlFor="motion" title="减少动画">
            <span className="switch">
              <input id="motion" type="checkbox" role="switch" checked={reduced} onChange={event => {
                const enabled = event.target.checked;
                setReduced(enabled);
                try { localStorage.setItem("timerbox.reducedMotion", String(enabled)); } catch { /* 本次会话仍然有效 */ }
                announce(enabled ? "已减少界面动画" : "已恢复界面动画");
              }} />
              <span className="track" />
            </span>
          </SettingRow>
        </div>
      </div>
      <div hidden={category !== "pet"}>
        <CompanionSettings active={active && category === "pet"} onChange={() => announce("陪伴设置已更新")} />
      </div>
      <div hidden={category !== "ai"}>
        <AiSettings active={active && category === "ai"} focusSignal={aiFocus}
          aiDailyLimit={cloud.dashboard?.membership?.entitlements?.ai_daily_limit} />
      </div>
      <div hidden={category !== "cloud"}>
        <h2>{state?.paired ? "已配对设备" : "设备连接"}</h2>
        <div className="panel settings-list cloud-panel">
          <SettingRow name="connection" icon={Laptop} title={state?.device_name || "连接状态"}
            hint={state?.paired ? state.email : state ? "未连接 · 在云端中心登录即可配对。" : cloud.msg ? "暂时无法读取设备状态" : "正在读取设备状态…"}>
            {!state && <button className="btn btn-ghost btn-sm" onClick={cloud.reload}>重新读取</button>}
            {onOpenCloud && <button className="btn btn-ghost btn-sm" onClick={onOpenCloud}>打开云端中心</button>}
          </SettingRow>
          <SettingRow name="sync" icon={RefreshCw} title="任务同步"
            hint={state?.paired ? "上次同步 · " + cloud.time(state.last_sync) : "配对后可同步本机任务计划。"}>
            {state?.paired && <button className="btn btn-ghost btn-sm" title="同步本机任务计划到云端" onClick={cloud.sync} disabled={cloud.busy}>同步本机计划</button>}
          </SettingRow>
          <p className="cloud-note">仅开启「由云端执行」的任务会加密上传登录信息。</p>
          {state?.insecure && <CloudInsecureNotice />}
          {state?.revoked_notice ? (
            <p className="cloud-notice" role="status">
              {state.revoked_notice}
            </p>
          ) : null}
          {state?.last_error ? (
            <p className="cloud-error" role="alert">同步失败：{state.last_error}</p>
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
        </div>
        {state && <>
          <h2>连接管理</h2>
          <div className="panel settings-list cloud-panel">
            <details className="cloud-panel">
              <summary><ChevronRight size={16} />{state?.paired ? "服务器与版本" : "服务器与配对"}</summary>
              {state?.paired && <SettingRow name="server" icon={Server} title="云端服务器" hint={state.origin || state.default_origin}>
                <span className="cloud-badge ok">已配对</span>
              </SettingRow>}
              {!state.paired && (
                <>
                  <div className="setting-row" data-setting="server">
                    <div>
                      <label htmlFor="cloud-origin">服务器</label>
                      {state?.default_is_placeholder ? (
                        // 官方服务器没配：不能再写「默认是官方服务器」，那等于指一个不存在的域名
                        <p id="cloud-origin-hint">
                          未内置服务器，请填写 HTTPS 地址。
                        </p>
                      ) : (
                        <p id="cloud-origin-hint">
                          自托管请填写 HTTPS 地址。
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
                        在网页控制台「设备」页生成一次性配对码。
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

              {active && category === "cloud" && <CloudVersion cloud={cloud} state={state} />}
            </details>
            {state?.paired && <SettingRow icon={Unplug} title="断开设备" hint="云端任务将改回本机执行。">
              <button className="btn btn-ghost btn-sm settings-danger" onClick={() => setConfirmUnpair(true)} disabled={cloud.busy}>断开</button>
            </SettingRow>}
          </div>
        </>}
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
