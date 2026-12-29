import { useEffect, useState } from "react";
import { api, type TrialPolicy, type TrialReport } from "../../api";

const fields: [Exclude<keyof TrialPolicy, "open">, string, number, number][] = [
  ["days", "体验天数", 1, 30], ["tasks", "任务数", 1, 5], ["accounts", "账号数", 1, 8],
  ["runs", "每日执行", 1, 80], ["ai", "每日 AI", 0, 80], ["daily_slots", "每日新名额", 1, 10000],
];

export default function TrialAdmin({ enabled }: { enabled: boolean }) {
  const [report, setReport] = useState<TrialReport>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [saved, setSaved] = useState(false);
  const [revision, reload] = useState(0);
  useEffect(() => {
    let alive = true;
    setError("");
    api.adminTrialPolicy().then(r => { if (alive) setReport(r); }).catch(err => {
      if (alive) setError(/404/.test(String(err)) ? "此云端版本暂不支持体验设置" : String(err));
    });
    return () => { alive = false; };
  }, [revision]);
  async function save(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!report || busy) return;
    const data = new FormData(event.currentTarget);
    const policy = { ...report.policy, open: data.has("open") };
    for (const [key] of fields) policy[key] = Number(data.get(key));
    if (!report.enabled && !window.confirm("启用限时体验将取消长期免费托管与注册赠月。现有免费托管用户进入 14 天过渡期，推荐改为首次付费奖励。启用后只能暂停新体验。确认启用？")) return;
    setBusy(true);
    setError("");
    setSaved(false);
    try { setReport(await api.adminTrialPolicy(policy)); setSaved(true); }
    catch (err) { setError(String(err)); }
    finally { setBusy(false); }
  }
  return <section className="panel cloud-list cloud-admin-panel trial-admin">
    <div className="cloud-admin-panel-head"><div><h2>云端限时体验</h2>
      {report && <p>{report.enabled ? (report.policy.open ? "开放领取" : "已暂停新领取") : "尚未启用"} · 每人限 1 台设备，首次成功托管开始计时。修改只影响新体验。</p>}
    </div><button className="btn btn-ghost btn-sm" disabled={busy} onClick={() => { setSaved(false); setReport(undefined); reload(revision + 1); }}>刷新数据</button></div>
    {error && <p role="alert" className="secondary-alert">{error}</p>}
    {!report && !error && <p role="status">读取体验策略…</p>}
    {report && <>
      {report.enabled ? <div className="trial-metrics">{[
        ["累计体验", report.total], ["今日激活", report.today + " / " + report.policy.daily_slots], ["体验中", report.active],
        ["过渡中", report.transition], ["今日执行", report.runs], ["已付费", report.paid],
        ["付费转化率", report.total ? (report.paid * 100 / report.total).toFixed(1) + "%" : "—"],
      ].map(([name, value]) => <div key={name}><small>{name}</small><strong>{value}</strong></div>)}</div>
      : <p className="membership-admin-note">预计 {report.affected_users} 位免费用户、{report.affected_tasks} 项任务进入 14 天过渡期。已发订阅不变。启用后停止注册赠月，免费版长期托管额度归零，好友首次实付奖励 7 天 Starter，每月最多 3 人。</p>}
      <form key={JSON.stringify(report.policy)} onSubmit={save} onChange={() => setSaved(false)}>
        <fieldset disabled={busy} className="trial-fields">
          {fields.map(([key, name, min, max]) => <label key={key}>{name}<input name={key} type="number" min={min} max={max} required defaultValue={report.policy[key]} /></label>)}
        </fieldset>
        <div className="trial-actions">
          <label><input type="checkbox" name="open" disabled={busy} defaultChecked={report.policy.open} /> 允许新用户领取</label>
          <button className="btn btn-primary btn-sm" disabled={busy || !enabled}>{busy ? "保存中…" : report.enabled ? "保存体验设置" : "确认启用新策略"}</button>
          {!enabled && <span>请先开启会员功能</span>}{saved && <span role="status">体验设置已保存</span>}
        </div>
      </form>
    </>}
  </section>;
}
