import { useEffect, useRef, useState } from "react";
import { CircleCheck } from "lucide-react";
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

interface Props {
  active: boolean;
  mode?: ThemeMode;
  onModeChange?: (mode: ThemeMode) => void;
  onOpenCloud?: () => void;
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
  active, mode, onModeChange, onOpenCloud,
  autostart,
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

  async function doUnpair() {
    try {
      await cloud.unpair();
    } finally {
      setConfirmUnpair(false);
    }
  }

  return (
    <section className="secondary" data-reduced-motion={reduced} id="view-settings" hidden={!active} aria-labelledby="settings-heading">
      <div className="page-head">
        <h1 id="settings-heading">设置</h1>
      </div>
      <p className="settings-save-status" role="status" aria-live="polite">{savedNotice}</p>
      <p className="page-lead">管理应用行为和外观。云端日常操作请前往云端中心。</p>
      <nav className="settings-section-nav" aria-label="设置分区">
        {[['settings-common', '常用'], ['settings-appearance', '外观'], ['settings-advanced', '高级'], ['cloud-heading', '云端'], ['settings-about', '关于与诊断']].map(([id, label]) => (
          <button key={id} type="button" onClick={() => document.getElementById(id)?.scrollIntoView?.({ block: "start", behavior: window.matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" })}>{label}</button>
        ))}
      </nav>
      <h2 className="secondary-heading" id="settings-common">常用</h2>
      <div className="panel settings-list">
        <div className="setting-row">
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
        <div className="setting-row">
          <div>
            <strong>通知</strong>
            <p>任务失败、需要核实或重新授权时提醒。通知权限由 {mac ? "macOS" : "Windows"} 管理。</p>
            {notice && <p role="status">{notice}</p>}
          </div>
          <button className="btn btn-ghost btn-sm" disabled={sending} onClick={() => void testNotification()}>发送测试通知</button>
        </div>
      </div>
      <h2 className="secondary-heading" id="settings-appearance">外观</h2>
      <div className="panel settings-list">
        {mode && onModeChange && <div className="setting-row theme-picker">
          <strong>界面主题</strong>
          <div className="theme-choices" role="group" aria-label="外观主题">
            {THEME_MODES.map(value => <button key={value} aria-pressed={mode === value} onClick={() => { onModeChange(value); announceSaved("主题已更新"); }}>
              <span className="theme-preview" data-mode={value} aria-hidden="true" />
              <span>{value === "system" ? "跟随系统" : MODE_LABEL[value]}
                {mode === value && <CircleCheck size={15} aria-hidden="true" />}
              </span>
            </button>)}
          </div>
        </div>}
        <div className="setting-row">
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
      </div>
      <h2 className="secondary-heading" id="settings-advanced">高级</h2>
      <div className="panel settings-list">
        <div className="setting-row">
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

      <AiSettings active={active} focusSignal={aiFocus} />

      <details className="panel settings-list cloud-panel">
        <summary className="setting-row">
          <div>
            <strong id="cloud-heading">高级配置：云端连接与配对</strong>
            <p id="cloud-hint">连接状态、服务器地址和手动配对设置。日常查看任务与记录请使用云端中心。</p>
          </div>
          <span className={`cloud-badge ${state?.paired ? "ok" : ""}`}>{state?.paired ? "已连接" : "未连接"}</span>
        </summary>
        {onOpenCloud && <div className="cloud-advanced-actions"><button className="btn btn-ghost btn-sm" onClick={onOpenCloud}>打开云端中心</button></div>}
        <p className="cloud-note">只有在任务卡上开启「由云端执行」的任务，才会把登录信息加密上传。</p>

        {state?.insecure && <CloudInsecureNotice />}

        {!state && <div className="setting-row"><span role="status">{cloud.msg ? "未能获取连接状态" : "正在读取连接状态…"}</span><button className="btn btn-ghost btn-sm" onClick={cloud.reload}>重新读取</button></div>}
        {state && !state.paired && (
          <>
            <div className="setting-row">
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
            <div className="setting-row">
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
          <div className="setting-row">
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

        {active && state && <CloudVersion cloud={cloud} state={state} />}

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

      <h2 className="secondary-heading" id="settings-about">关于与诊断</h2>
      <SettingsAbout focusSignal={aboutFocus} update={update} />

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
