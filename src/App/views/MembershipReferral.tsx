import { useCallback, useEffect, useRef, useState } from "react";
import { Check, Copy, Gift, RefreshCw } from "lucide-react";
import { api, type ReferralSummary } from "../../api";
import { fmtDateTime, tierName } from "./membershipModel";
import "./membership.css";

/**
 * 推荐有礼（方案 §3.11）：老用户专属推荐码/链接、邀请进度、规则说明与奖励记录。
 * 独立成块避免会员中心主文件继续膨胀；数据与操作都走云端 `/api/app/referrals*`。
 */
export default function MembershipReferral({ onClose, notify }: { onClose: () => void; notify: (text: string) => void }) {
  const [data, setData] = useState<ReferralSummary | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState("");
  const [copied, setCopied] = useState(false);
  const [appeal, setAppeal] = useState("");
  const alive = useRef(true);

  const load = useCallback(async (showLoading = false) => {
    if (showLoading) setLoading(true);
    try {
      const s = await api.getReferralSummary();
      if (!alive.current) return;
      setData(s);
      setError("");
    } catch (e) {
      if (!alive.current) return;
      setError(String(e));
    } finally {
      if (alive.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    alive.current = true;
    void load(true);
    return () => {
      alive.current = false;
    };
  }, [load]);

  async function generate() {
    if (busy) return;
    setBusy("code");
    try {
      const s = await api.createReferralCode();
      if (!alive.current) return;
      setData(s);
      notify("推荐码已生成");
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy("");
    }
  }

  async function copy(text: string) {
    try {
      if (!navigator.clipboard?.writeText) {
        notify("当前环境不支持自动复制，请手动选中复制");
        return;
      }
      await navigator.clipboard.writeText(text);
      setCopied(true);
      notify("已复制推荐链接");
    } catch {
      notify("复制失败，请手动选中复制");
    }
  }

  async function submitAppeal(e: React.FormEvent) {
    e.preventDefault();
    const note = appeal.trim();
    if (!note) {
      setError("请填写申诉说明");
      return;
    }
    if (busy) return;
    setBusy("appeal");
    try {
      await api.appealReferral(note);
      notify("申诉已提交，管理员复核后会解除限制或通知你");
      setAppeal("");
      await load();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy("");
    }
  }

  const statusText = (r: ReferralSummary["relations"][number]): string => {
    if (r.status === "pending") return "待达成";
    if (r.status === "achieved") {
      if (r.reward_status === "granted") return "已达成 · 已发放奖励";
      if (r.reward_status === "limit_reached") return "已达成 · 本月奖励名额已满";
      if (r.reward_status === "revoked") return "已达成 · 奖励已撤销";
      return "已达成";
    }
    if (r.reward_status === "blocked") return "风控拦截未发放";
    return "已拒绝";
  };

  return (
    <section className="panel membership-referral" aria-label="推荐有礼">
      <div className="membership-section-head">
        <div>
          <h2>推荐有礼</h2>
          <p>邀请好友注册 TimerBox。好友完成注册并首次绑定设备或完成一次云端任务后，你可获得会员时长奖励。</p>
        </div>
        <div className="membership-expiring-actions">
          <button className="btn btn-ghost btn-sm" type="button" onClick={() => void load()} disabled={!!busy} aria-label="刷新推荐信息">
            <RefreshCw size={14} aria-hidden="true" />刷新
          </button>
          <button className="btn btn-ghost btn-sm" type="button" onClick={onClose}>返回会员概览</button>
        </div>
      </div>

      {error && <p className="secondary-alert" role="alert">{error}</p>}
      {loading && !data && <p className="cloud-center-empty">正在读取推荐信息…</p>}

      {data && (
        <>
          {!data.enabled && (
            <div className="membership-metrics-note" role="status">
              <strong>推荐活动尚未开启</strong>
              <p>会员功能上线后自动生效；规则如下，开启后即可生成专属推荐码。</p>
            </div>
          )}

          {data.enabled && data.flagged && (
            <div className="membership-expiring" role="alert">
              <strong>推荐活动参与受限</strong>
              <span>
                原因：{data.flag_reason || "风控限制"}。受限期间无法生成新的推荐码，待达成的推荐关系也不会发放奖励；已获得的奖励记录保留。
              </span>
              {data.appealed_at > 0 ? (
                <p className="hint">已于 {fmtDateTime(data.appealed_at)} 提交申诉：{data.appeal_note || "—"}。管理员复核后会解除限制或通知结果。</p>
              ) : (
                <form className="membership-referral-appeal" onSubmit={(e) => void submitAppeal(e)}>
                  <label>
                    申诉说明
                    <input
                      value={appeal}
                      onChange={(e) => setAppeal(e.target.value)}
                      placeholder="说明邀请的好友是真实注册，如可提供对方邮箱"
                      aria-label="推荐申诉说明"
                    />
                  </label>
                  <button className="btn btn-ghost btn-sm" type="submit" disabled={!!busy}>
                    {busy === "appeal" ? "提交中…" : "提交申诉"}
                  </button>
                </form>
              )}
            </div>
          )}

          {data.enabled && data.eligible && (
            <div className="membership-referral-code">
              {data.code ? (
                <>
                  <div>
                    <span className="membership-referral-label">我的推荐码</span>
                    <code className="membership-referral-code-value">{data.code}</code>
                  </div>
                  <div className="membership-referral-link">
                    <span className="membership-referral-label">推荐链接</span>
                    <code>{data.link}</code>
                    <button className="btn btn-ghost btn-sm" type="button" onClick={() => data.link && void copy(data.link)}>
                      {copied ? <Check size={14} aria-hidden="true" /> : <Copy size={14} aria-hidden="true" />}
                      {copied ? "已复制" : "复制链接"}
                    </button>
                  </div>
                </>
              ) : (
                <div>
                  <p>生成专属推荐码和推荐链接，分享给好友即可开始邀请。</p>
                  <button className="btn btn-primary btn-sm" type="button" disabled={!!busy} onClick={() => void generate()}>
                    <Gift size={14} aria-hidden="true" />
                    {busy === "code" ? "生成中…" : "生成我的推荐码"}
                  </button>
                </div>
              )}
            </div>
          )}

          {data.enabled && !data.eligible && !data.flagged && (
            <p className="membership-metrics-note" role="status">{data.reason || "当前账号暂不参与推荐活动"}</p>
          )}

          <div className="membership-referral-stats" role="list" aria-label="推荐进度">
            <div role="listitem"><strong>{data.stats.invited}</strong><span>已邀请</span></div>
            <div role="listitem"><strong>{data.stats.achieved}</strong><span>已达成奖励</span></div>
            <div role="listitem"><strong>{data.stats.remaining_this_month}</strong><span>本月剩余可奖励人数</span></div>
            <div role="listitem"><strong>{data.stats.total_reward_days}<small> 天</small></strong><span>累计获得会员天数</span></div>
          </div>

          <div className="membership-referral-rule">
            <h3>活动规则</h3>
            <ul>
              <li>好友通过你的推荐链接/推荐码注册，仍照常获得新用户注册福利，推荐奖励不会减少好友的福利。</li>
              <li>有效条件：好友完成注册后，<strong>首次成功绑定设备或完成一次云端任务</strong>即达成。</li>
              <li>奖励：每位达成的好友给邀请人 <strong>{data.rule.days} 天 {data.rule.tier_name}</strong>，接续当前会员有效期末；没有有效会员时从发放时刻开始。不创建订单、不自动续费、不消耗首购优惠。</li>
              <li>上限：每位邀请人每自然月最多奖励 <strong>{data.rule.monthly_limit} 人</strong>（按 {data.rule.month_timezone === "Asia/Shanghai" ? "北京时间" : data.rule.month_timezone} 自然月统计），本月还剩 {data.stats.remaining_this_month} 人；达到上限后本月新达成的推荐不再奖励。</li>
              <li>资格：仅有效普通账号参与，管理员、测试账号、已封禁和被风控限制的账号不参与；不能邀请自己。</li>
              <li>风控：确认恶意注册或虚假推荐的，可撤销尚未使用的奖励并限制参与；已使用记录保留。共享网络/IP 只作为复核提示，不作为唯一判定依据，可在本页提交申诉。</li>
              <li>规则版本 {data.rule.version}：奖励档位、天数与月上限在建立推荐关系时锁定，后续规则调整只影响新建立的推荐关系。</li>
            </ul>
          </div>

          <div className="membership-referral-list">
            <h3>推荐记录</h3>
            {data.relations.length === 0 ? (
              <p className="cloud-center-empty">还没有推荐记录。</p>
            ) : (
              <div className="membership-table-wrap">
                <table className="membership-table">
                  <thead>
                    <tr><th>被邀请人</th><th>状态</th><th>达成方式</th><th>奖励</th><th>发放时间</th></tr>
                  </thead>
                  <tbody>
                    {data.relations.map((r) => (
                      <tr key={r.id} className="membership-referral-item">
                        <td>{r.invitee}</td>
                        <td>{statusText(r)}</td>
                        <td>
                          {r.achievement_by === "device" ? "首次绑定设备" : r.achievement_by === "cloud_task" ? "完成云端任务" : "—"}
                        </td>
                        <td>{r.reward_days} 天 {tierName(r.reward_tier)}</td>
                        <td>
                          {r.reward_start_at && r.reward_end_at
                            ? `${fmtDateTime(r.reward_start_at)} 至 ${fmtDateTime(r.reward_end_at)}`
                            : r.achieved_at
                              ? `达成于 ${fmtDateTime(r.achieved_at)}`
                              : "—"}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        </>
      )}
    </section>
  );
}
