import { useEffect, useRef, useState } from "react";
import { api, type ProbeReport, type SiteTemplate } from "../../api";
import { CHECKIN_KIND_LABEL, hostOf } from "../../checkin";
import type { NewCheckin } from "../meta";
import type { Notify } from "../useToast";
import { CreateLogo, SiteButton } from "./CreateSitePicker";

interface Props {
  templates: SiteTemplate[];
  value: NewCheckin;
  onChange: (next: NewCheckin) => void;
  onTemplates: (list: SiteTemplate[]) => void;
  /** 模板健康度提示：待验证的必须说清「还没实测」 */
  hint: (t: SiteTemplate) => string | null;
  notify: Notify;
  onOpen: (page: "site" | "add") => void;
}

/**
 * 识别站点是只读的：只发不带凭据的请求，不登录、不点任何东西。
 */
export function AddCheckinSite({ onTemplates, onChange, notify }: Pick<Props, "onTemplates" | "onChange" | "notify">) {
  const [siteUrl, setSiteUrl] = useState("");
  const [saving, setSaving] = useState(false);
  const [probing, setProbing] = useState(false);
  const [probe, setProbe] = useState<ProbeReport | null>(null);
  const [probeError, setProbeError] = useState<string | null>(null);
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  async function probeSite() {
    const url = siteUrl.trim();
    if (!url || probing || saving) return;
    setProbing(true);
    setProbe(null);
    setProbeError(null);
    try {
      const next = await api.probeSite(url);
      if (mounted.current) setProbe(next);
    } catch (e) {
      if (mounted.current) setProbeError(String(e));
    } finally {
      if (mounted.current) setProbing(false);
    }
  }

  /** 把识别出的站点加进列表并选中它。保存的是后端给的草稿，后端会再校验一遍。 */
  async function addSite() {
    if (!probe || saving) return;
    setSaving(true);
    const site = probe.template;
    try {
      await api.addCheckinSite(site);
      if (!mounted.current) return;
      const list = await api.listCheckinTemplates();
      if (!mounted.current) return;
      onTemplates(list);
      const added = list.find((t) => t.id === site.id);
      onChange({ template: site.id, method: added?.methods[0]?.id ?? "" });
      notify(`已添加「${probe.label}」。这个站点还没有在真实账号上验证过。`);
    } catch (e) {
      notify(`添加站点失败: ${e}`, "error");
    } finally {
      if (mounted.current) setSaving(false);
    }
  }

  return (
    <div className="site-probe">
      <label className="field">
        <span>站点地址</span>
        <input
          value={siteUrl}
          disabled={probing || saving}
          onChange={(event) => { setSiteUrl(event.target.value); setProbe(null); setProbeError(null); }}
          onKeyDown={(event) => {
            if (event.key === "Enter") {
              event.preventDefault();
              void probeSite();
            }
          }}
          placeholder="https://…"
          inputMode="url"
          autoComplete="off"
          spellCheck={false}
        />
      </label>
      <button
        type="button"
        className="btn"
        disabled={probing || saving || !siteUrl.trim()}
        onClick={() => void probeSite()}
      >
        {probing ? "识别中…" : "识别"}
      </button>
      {probeError && <p className="hint site-probe-error">{probeError}</p>}
      {probe && (
        <div className="probe-card" role="status">
          <strong>{probe.label}</strong>
          <span className="probe-meta">
            {probe.origin}
            {probe.version ? ` · 版本 ${probe.version}` : ""}
          </span>
          <span>
            登录方式：
            {probe.login_methods
              .map((o) => (o.enabled ? o.label : `${o.label}（未开通）`))
              .join("、")}
          </span>
          <span>签到方式：{CHECKIN_KIND_LABEL[probe.checkin]}</span>
          {probe.notes.map((note) => (
            <span key={note} className="hint">
              {note}
            </span>
          ))}
          <button
            type="button"
            className="btn btn-primary"
            disabled={saving}
            onClick={() => void addSite()}
          >
            添加这个站点
          </button>
        </div>
      )}
    </div>
  );
}

export default function CheckinForm({ templates, value, onChange, onTemplates, hint, notify, onOpen }: Props) {
  const tpl = templates.find((t) => t.id === value.template);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);
  if (!tpl) return null;

  async function removeSite() {
    if (!tpl || !tpl.id.startsWith("custom:")) return;
    const label = tpl.label;
    try {
      await api.removeCheckinSite(tpl.id);
      if (!mounted.current) return;
      const list = await api.listCheckinTemplates();
      if (!mounted.current) return;
      onTemplates(list);
      const first = list[0];
      onChange({ template: first.id, method: first.methods[0]?.id ?? "" });
      notify(`已移除「${label}」`);
    } catch (e) {
      notify(`移除站点失败: ${e}`, "error");
    }
  }

  return (
    <div className="checkin-form create-web">
      <div className="create-line">
        <h3>签到站点</h3>
        {!value.task && <button type="button" className="create-link" onClick={() => onOpen("add")}>添加其它站点</button>}
      </div>
      {value.task ? <div className="site-select"><CreateLogo id={tpl.id} /><strong>{tpl.label}</strong></div> :
        <SiteButton site={{ id: tpl.id, label: tpl.label + (tpl.id.startsWith("custom:") ? "（自行添加）" : ""), note: hostOf(tpl.origin) }} onOpen={() => onOpen("site")} />}
      {value.task && hint(tpl) && <p className="hint">{hint(tpl)}</p>}
      {!value.task && tpl.id.startsWith("custom:") &&
        <button type="button" className="create-link" onClick={() => void removeSite()}>移除「{tpl.label}」</button>}
      {(tpl.alt_origins?.length ?? 0) > 0 && (
        <label className="field">
          <span>站点入口</span>
          <select
            value={value.origin ?? tpl.origin}
            onChange={(event) => onChange({ ...value, origin: event.target.value })}
          >
            {[tpl.origin, ...(tpl.alt_origins ?? [])].map((entry) => (
              <option key={entry} value={entry}>
                {hostOf(entry)}
              </option>
            ))}
          </select>
        </label>
      )}
      <div className="field" role="group" aria-label="登录方式">
        <span>登录方式</span>
        <div className="field-row">
          {tpl.methods.map((m) => (
            <button
              key={m.id}
              type="button"
              className="week-pill"
              aria-pressed={m.id === value.method}
              onClick={() => onChange({ ...value, method: m.id })}
            >
              {m.label}
            </button>
          ))}
        </div>
      </div>
      {value.task ? <p className="hint">
        {`将打开一个浏览器窗口，请在其中完成 ${tpl.label} 登录，登录成哪个账号，这个任务就用哪个账号。`}
        {tpl.id === "agentrouter.daily-login" && (value.method === "site"
          ? "站内登录由本人完成，本机只定时核对今日流水，不保存密码。"
          : "本机通过浏览器授权，绑定后按计划自动重登并核对今日奖励流水。")}
        {tpl.id !== "agentrouter.daily-login" && value.method !== "site" && tpl.methods.every((m) => !m.verified) &&
          "这些登录方式待实测。当前账号需在两个不同日期取得签到证据，期间重启 TimerBox，之后才按计划执行。"}
        {tpl.alt_origins?.length
          ? "原域名打不开时，可以在「站点入口」里换用站点公布的备用域名；备用域名下的登录还没有实测过。"
          : ""}
      </p> : <p className="hint">
        {value.method === "site" ? "请在站点内登录，不保存站点密码。" : "在浏览器中完成登录，绑定成功后创建任务。"}
        {value.origin && value.origin !== tpl.origin && "备用域名下的登录尚未实测。"}
      </p>}
    </div>
  );
}
