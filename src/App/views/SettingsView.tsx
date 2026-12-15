import { useState } from "react";
import { GAP_LIMIT } from "../../normalize";
import CloudInsecureNotice from "../CloudInsecureNotice";
import type { CloudCtl } from "../useCloud";
import type { UpdateController } from "../../useUpdate";
import ConfirmDialog from "../../ConfirmDialog";
import SettingsAbout from "./SettingsAbout";

interface Props {
  active: boolean;
  autostart: boolean;
  onAutostart: (enabled: boolean) => void;
  gapSeconds: number;
  onGapChange: (raw: string) => void;
  onGapBlur: () => void;
  cloud: CloudCtl;
  /** 导航上点了「有更新」的红点：展开并滚到更新历史 */
  aboutFocus: number;
  update: UpdateController;
}

/** 设置：开机自启、任务内账号间隔、云端控制面，以及关于与更新历史 */
export default function SettingsView({
  active,
  autostart,
  onAutostart,
  gapSeconds,
  onGapChange,
  onGapBlur,
  cloud,
  aboutFocus,
  update,
}: Props) {
  const state = cloud.cloud;
  const [confirmUnpair, setConfirmUnpair] = useState(false);
  const canPair = !cloud.busy && cloud.code.trim() !== "";

  async function doUnpair() {
    try {
      await cloud.unpair();
    } finally {
      setConfirmUnpair(false);
    }
  }

  return (
    <section id="view-settings" hidden={!active} aria-labelledby="settings-heading">
      <div className="page-head">
        <h1 id="settings-heading">设置</h1>
      </div>
      <div className="panel settings-list">
        <div className="setting-row">
          <div>
            <label htmlFor="autostart">开机自启动</label>
            <p id="autostart-hint">登录 Windows 后启动 TimerBox，让定时任务继续运行。</p>
          </div>
          <span className="switch">
            <input
              id="autostart"
              type="checkbox"
              role="switch"
              aria-describedby="autostart-hint"
              checked={autostart}
              onChange={(event) => onAutostart(event.target.checked)}
            />
            <span className="track" />
          </span>
        </div>
        <div className="setting-row">
          <div>
            <label htmlFor="account-gap">任务内账号间隔</label>
            <p id="account-gap-hint">两次账号执行之间的等待时间，可降低请求过于频繁的概率。</p>
          </div>
          <div className="setting-unit">
            <input
              id="account-gap"
              aria-describedby="account-gap-unit account-gap-hint"
              type="number"
              min={0}
              max={GAP_LIMIT}
              value={gapSeconds}
              onBlur={onGapBlur}
              onChange={(e) => onGapChange(e.target.value)}
            />
            <span id="account-gap-unit">秒</span>
          </div>
        </div>
      </div>

      <div className="panel settings-list cloud-panel" aria-labelledby="cloud-heading">
        <div className="setting-row">
          <div>
            <label id="cloud-heading">云端控制面</label>
            <p id="cloud-hint">
              把任务计划同步到自己的服务器，网页上能看结果、点「立即执行」。只有在任务卡上开了「由云端执行」的任务，才会把登录信息加密上传。
            </p>
          </div>
          <span className={`cloud-badge ${state?.paired ? "ok" : ""}`}>
            {state?.paired ? "已连接" : "未连接"}
          </span>
        </div>

        {state?.insecure && <CloudInsecureNotice />}

        {!state?.paired && (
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
                <button className="btn" onClick={cloud.test} disabled={cloud.busy}>
                  测试连接
                </button>
              </div>
            </div>
            <div className="setting-row">
              <div>
                <label htmlFor="cloud-code">配对码</label>
                <p id="cloud-code-hint">
                  在网页「设备」页生成 8 位配对码，10 分钟内有效、只能用一次。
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
              <button className="btn" onClick={cloud.sync} disabled={cloud.busy}>
                立即同步
              </button>
              <button className="btn btn-ghost" onClick={() => setConfirmUnpair(true)} disabled={cloud.busy}>
                断开
              </button>
            </div>
          </div>
        )}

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
        <p className="cloud-note">
          任务卡上开启「由云端执行」后（New API 一族的签到、单个账号的刷步），电脑关机时由云端按计划代为执行，结果会回到「执行日志」。
        </p>
      </div>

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
