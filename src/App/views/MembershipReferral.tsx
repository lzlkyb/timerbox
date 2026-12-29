import { useCallback, useEffect, useRef, useState } from "react";
import { Copy, Gift, Share2 } from "lucide-react";
import { api, type ReferralSummary } from "../../api";
import { fmtDate, fmtDateTime, tierName, tierSub } from "./membershipModel";
import { Panorama } from "./MembershipOverview";
import "./membership.css";

/**
 * 推荐有礼（方案 §3.11）：老用户专属推荐码/链接、邀请进度、规则说明与奖励记录。
 * 独立成块避免会员中心主文件继续膨胀；数据与操作都走云端 `/api/app/referrals*`。
 */
export default function MembershipReferral({ notify, refresh }: { refresh: number; notify: (text: string) => void }) {
  const [data, setData] = useState<ReferralSummary | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState("");
  const [appeal, setAppeal] = useState("");
  const alive = useRef(true);

  const request = useRef(0);
  const load = useCallback(async (showLoading = false) => {
    if (showLoading) setLoading(true);
    const id = ++request.current;
    try {
      const s = await api.getReferralSummary();
      if (!alive.current || id !== request.current) return;
      setData(s);
      setError("");
    } catch (e) {
      if (!alive.current || id !== request.current) return;
      setError(String(e));
    } finally {
      if (alive.current && id === request.current) setLoading(false);
    }
  }, []);

  useEffect(() => {
    alive.current = true;
    void load(true);
    return () => {
      alive.current = false;
    };
  }, [load, refresh]);

  async function generate() {
    if (busy) return;
    setBusy("code");
    try {
      const s = await api.createReferralCode();
      if (!alive.current) return;
      setData(s);
      setError("");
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
      notify(text === data?.link ? "已复制推荐链接" : "已复制推荐码");
    } catch {
      notify("复制失败，请手动选中复制");
    }
  }

  async function shareInvite() {
    if (!data?.link) return;
    if (navigator.share) {
      try {
        await navigator.share({ title: "TimerBox 好友邀请", text: "注册并体验 TimerBox 云端功能", url: data.link });
        return;
      } catch (e) {
        if (e instanceof DOMException && e.name === "AbortError") return;
      }
    }
    await copy(data.link);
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
    <section className="ma-page membership-referral" aria-label="推荐有礼">
      {error && (
        <p className="secondary-alert" role="alert">
          {error}
        </p>
      )}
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
                原因：{data.flag_reason || "风控限制"}
                。受限期间无法生成新的推荐码，待达成的推荐关系也不会发放奖励；已获得的奖励记录保留。
              </span>
              {data.appealed_at > 0 ? (
                <p className="hint">
                  已于 {fmtDateTime(data.appealed_at)} 提交申诉：{data.appeal_note || "—"}
                  。管理员复核后会解除限制或通知结果。
                </p>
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

          {data.enabled && data.eligible && !data.flagged && (
            <section className="ma-hero" data-tier="plus">
              <Panorama />
              <div className="ma-brand">TIMERBOX REWARDS</div>
              <h2>
                邀请好友，赢 {data.rule.days} 天{tierSub(data.rule.tier) || data.rule.tier_name}
              </h2>
              <p>{data.rule.condition ?? "好友注册后首次绑定设备或完成一次云端任务即可达成。"}</p>
              {data.code ? (
                <div className="ma-line membership-referral-actions">
                  {data.link && (
                    <button className="ma-main" onClick={() => void shareInvite()}>
                      <Share2 />
                      分享邀请链接
                    </button>
                  )}
                  {data.link && (
                    <button className="ma-soft" title="复制邀请链接" onClick={() => void copy(data.link!)}>
                      <Copy />复制链接
                    </button>
                  )}
                  <button className="ma-soft" title="复制推荐码" onClick={() => data.code && void copy(data.code)}>
                    {data.code}
                    <Copy />
                  </button>
                </div>
              ) : (
                <button className="ma-main" disabled={!!busy} onClick={() => void generate()}>
                  <Gift />
                  {busy === "code" ? "生成中…" : "生成我的推荐码"}
                </button>
              )}
            </section>
          )}
          {data.enabled && (
            <section className="membership-referral-steps" aria-label="邀请流程">
              <h3>邀请流程</h3>
              <ol>
                <li><span>1</span><strong>分享链接</strong><small>好友打开后自动带入推荐码</small></li>
                <li><span>2</span><strong>好友注册</strong><small>{data.rule.version === "purchase-v2" ? "好友可按规则使用自己的云端体验" : "好友仍可领取自己的注册福利"}</small></li>
                <li><span>3</span>{data.rule.version === "purchase-v2" ? <><strong>好友首次付费</strong><small>实付入账后发放，退款后复核</small></> : <><strong>完成首次使用</strong><small>首次绑定设备或完成云端任务</small></>}</li>
                <li><span>4</span><strong>奖励到账</strong><small>{data.rule.days} 天 {data.rule.tier_name} 发给你</small></li>
              </ol>
              <p>{data.rule.version === "purchase-v2" ? "奖励归邀请人。好友退款时会复核奖励。" : "奖励归邀请人；好友的注册福利不受影响。"}</p>
            </section>
          )}
          {data.enabled && !data.eligible && !data.flagged && (
            <p role="status">{data.reason || "当前账号暂不参与推荐活动"}</p>
          )}
          <div className="ma-title">
            <h2>本月奖励</h2>累计获得 {data.stats.total_reward_days} 天
          </div>
          <section className="membership-referral-month" aria-label="本月奖励进度">
            {data.rule.monthly_limit > 0 ? (
              <>
                <div><strong>{data.stats.rewarded_this_month}</strong><span> / {data.rule.monthly_limit} 人已获得</span></div>
                <progress max={data.rule.monthly_limit} value={Math.min(data.stats.rewarded_this_month, data.rule.monthly_limit)} aria-label="本月奖励名额使用情况" />
                <small>还可获得 {data.stats.remaining_this_month} 人的奖励</small>
              </>
            ) : (
              <><strong>本月奖励已暂停</strong><small>当前每月奖励名额为 0，已达成的邀请仍会保留记录。</small></>
            )}
          </section>
          {data.rule.monthly_limit > 0 && data.rule.monthly_limit <= 5 ? (
            <section className="ma-box ma-prizes" aria-label="推荐进度">
              {Array.from({ length: data.rule.monthly_limit }, (_, i) => (
                <div key={i} data-got={i < data.stats.rewarded_this_month}>
                  <Gift />+{data.rule.days} 天<span>{i < data.stats.rewarded_this_month ? "已获得" : "待邀请"}</span>
                </div>
              ))}
            </section>
          ) : (
            <div className="ma-box ma-extra">
              本月已奖励 {data.stats.rewarded_this_month} 人，剩余 {data.stats.remaining_this_month} 人
            </div>
          )}
          <div className="ma-title">
            <h2>邀请记录</h2>
            <span>
              已达成 {data.stats.achieved} 人 · 待达成 {data.stats.pending} 人
            </span>
          </div>
          <div className="ma-box ma-history">
            {!data.relations.length && <div className="ma-empty">还没有推荐记录。</div>}
            {data.relations.map((r) => (
              <div key={r.id}>
                <strong>{r.invitee}</strong>
                <span>
                  {r.achievement_by === "purchase" ? "首次付费" : r.achievement_by === "device"
                    ? "首次绑定设备"
                    : r.achievement_by === "cloud_task"
                      ? "完成云端任务"
                      : ""}
                </span>
                <span>{statusText(r)}</span>
                {r.status === "pending" && <small className="membership-referral-next">{data.rule.version === "purchase-v2" ? "等待好友首次付费" : "等待好友首次绑定设备或完成云端任务"}</small>}
                {r.reward_status === "limit_reached" && <small className="membership-referral-next">本月名额已用完，此记录不会自动顺延发放</small>}
                {r.reward_status === "blocked" && <small className="membership-referral-next">如认为有误，可在页面上方提交申诉</small>}
                {r.reward_status === "revoked" && <small className="membership-referral-next">奖励已撤销；如有疑问请联系管理员</small>}
                {r.reward_status === "granted" && (
                  <b>
                    +{r.reward_days} 天 {tierName(r.reward_tier)}
                  </b>
                )}
                <span>
                  {r.reward_start_at && r.reward_end_at && r.reward_status === "granted"
                    ? fmtDate(r.reward_start_at) + " 至 " + fmtDate(r.reward_end_at)
                    : r.achieved_at
                      ? "达成于 " + fmtDate(r.achieved_at)
                      : "—"}
                </span>
              </div>
            ))}
          </div>
          <details className="ma-rules">
            <summary>推荐有礼 · 活动规则</summary>
            {data.eligible && !data.flagged && data.link && (
              <p>
                邀请链接：<code>{data.link}</code>
              </p>
            )}
            <p>
              本月剩余可奖励人数：{data.stats.remaining_this_month}，累计获得会员天数：{data.stats.total_reward_days}。
            </p>
            <ul>
              <li>{data.rule.version === "purchase-v2" ? "好友通过你的推荐链接/推荐码注册，可按规则使用自己的云端体验，推荐奖励不会减少好友的权益。" : "好友通过你的推荐链接/推荐码注册，仍照常获得新用户注册福利，推荐奖励不会减少好友的福利。"}</li>
              <li>
                有效条件：<strong>{data.rule.condition ?? "好友完成注册后，首次成功绑定设备或完成一次云端任务即达成。"}</strong>
              </li>
              <li>
                奖励：每位达成的好友给邀请人{" "}
                <strong>
                  {data.rule.days} 天 {data.rule.tier_name}
                </strong>
                ，接续当前会员有效期末；没有有效会员时从发放时刻开始。不创建订单、不自动续费、不消耗首购优惠。
              </li>
              <li>
                上限：每位邀请人每自然月最多奖励 <strong>{data.rule.monthly_limit} 人</strong>（按{" "}
                {data.rule.month_timezone === "Asia/Shanghai" ? "北京时间" : data.rule.month_timezone}{" "}
                自然月统计），本月还剩 {data.stats.remaining_this_month} 人；达到上限后本月新达成的推荐不再奖励。
              </li>
              <li>资格：仅有效普通账号参与，管理员、测试账号、已封禁和被风控限制的账号不参与；不能邀请自己。</li>
              <li>
                风控：确认恶意注册或虚假推荐的，可撤销尚未使用的奖励并限制参与；已使用记录保留。共享网络/IP
                只作为复核提示，不作为唯一判定依据，可在本页提交申诉。
              </li>
              <li>
                规则版本 {data.rule.version}
                ：奖励档位、天数与月上限在建立推荐关系时锁定，后续规则调整只影响新建立的推荐关系。
              </li>
            </ul>
          </details>
        </>
      )}
    </section>
  );
}
